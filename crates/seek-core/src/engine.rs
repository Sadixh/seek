//! The search engine: owns the index, the application list and history, runs
//! queries on a dedicated thread, and keeps the index current.

use crate::calc;
use crate::content;
use crate::fold::fold;
use crate::i18n::{M, fmt, tr};
use crate::index::search::{self as isearch, Plan, Source};
use crate::index::segment::{self, Segment};
use crate::index::state::{FsEvent, IndexState};
use crate::index::{F_DIR, F_HIDDEN, F_OFFLINE, F_ROOT, F_SYSTEM, MemTable};
use crate::matcher::{MatchClass, Myers, Term, match_best, match_contiguous};
use crate::query::{self, Kind, ParseContext, Query, QueryError};
use crate::results::{Action, App, AppEntry, Command, Glyph, IconKey, Item, ItemKind, highlight, parse_apps, serialize_apps};
use crate::settings::Settings;
use crate::time::now_unix;
use crate::usage::Usage;
use crate::websearch;
use crate::winsettings::SETTINGS;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::scan::{self, Control, Progress, ScanConfig};
#[cfg(windows)]
use crate::watch::{Action as WAction, WatchMsg, Watcher};

/// Maximum number of items in a result set (visible rows scroll).
pub const MAX_ITEMS: usize = 30;

/// Notifications from the engine to the UI. Called from engine threads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Notice {
    /// Results for this generation are ready.
    Results(u64),
    /// Index status changed.
    Status,
}

/// Index lifecycle phase.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Starting,
    /// No folders configured.
    NoRoots,
    /// First scan, no usable index yet.
    Building,
    /// Index ready; a background check may be running.
    Ready,
    Paused,
}

/// Index status for the UI.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    pub entries: u64,
    pub scanning: bool,
    pub scanned: u64,
    pub denied: u64,
    pub missing_roots: Vec<String>,
    pub file_bytes: u64,
    pub updated: i64,
    pub last_scan_ms: u64,
    pub watching: bool,
    pub error: Option<String>,
}

/// A finished query.
#[derive(Clone, Debug, Default)]
pub struct ResultSet {
    pub generation: u64,
    pub query: String,
    pub items: Vec<Item>,
    /// Time spent composing results, microseconds.
    pub micros: u64,
    /// Optional status line (indexing progress, hints).
    pub note: Option<String>,
}

struct Request {
    generation: u64,
    text: String,
}

enum Cmd {
    Start,
    Rebuild {
        force: bool,
    },
    /// A watcher message, tagged with the epoch of the watcher that sent it.
    #[cfg(windows)]
    Watch(u64, WatchMsg),
    #[cfg(windows)]
    ScanDone {
        table: Arc<Mutex<MemTable>>,
        stats: scan::Stats,
        hash: u64,
        force: bool,
    },
    Pause(bool),
    Settings(Arc<Settings>),
    ClearCache,
    /// A volume arrived or the system resumed: re-check missing roots.
    Recheck,
    Shutdown,
}

/// Capacity of the indexer's command queue.
const CMD_QUEUE: usize = 4096;
/// Most watcher batches that may wait in that queue at once.
const WATCH_QUEUE: usize = 1024;

/// Bounds how many watcher batches wait in the indexer's queue.
///
/// The watcher thread never blocks on a full queue: blocking there could
/// deadlock with the indexer, which joins the watcher thread when settings
/// change, indexing pauses or Seek exits. The bound also leaves room in the
/// queue for commands from the UI and for scan results, so those sends do not
/// block either. A batch over the bound is dropped and recorded; the indexer
/// then reconciles with a rescan, as for a kernel buffer overflow.
#[derive(Debug, Default)]
struct WatchGate {
    pending: AtomicUsize,
    lost: AtomicBool,
}

impl WatchGate {
    /// Queues `msg` without blocking, or records that it was lost.
    fn forward<T>(&self, tx: &SyncSender<T>, msg: T) {
        if self.pending.fetch_add(1, Ordering::AcqRel) >= WATCH_QUEUE {
            self.pending.fetch_sub(1, Ordering::AcqRel);
            self.lost.store(true, Ordering::Release);
            return;
        }
        if tx.try_send(msg).is_err() {
            self.pending.fetch_sub(1, Ordering::AcqRel);
            self.lost.store(true, Ordering::Release);
        }
    }

    /// The indexer took one batch off the queue.
    fn received(&self) {
        // Never below zero: a count that wrapped would drop every batch.
        let mut n = self.pending.load(Ordering::Acquire);
        while n > 0 {
            match self.pending.compare_exchange_weak(n, n - 1, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => break,
                Err(now) => n = now,
            }
        }
    }

    /// True (once) if a batch was dropped since the last call.
    fn take_lost(&self) -> bool {
        self.lost.swap(false, Ordering::AcqRel)
    }
}

type Notify = Box<dyn Fn(Notice) + Send + Sync>;

struct Inner {
    data_dir: PathBuf,
    settings: RwLock<Arc<Settings>>,
    state: RwLock<Option<IndexState>>,
    building: Mutex<Option<Arc<Mutex<MemTable>>>>,
    apps: RwLock<Arc<Vec<AppEntry>>>,
    usage: Mutex<Usage>,
    status: Mutex<Status>,
    #[cfg(windows)]
    progress: Mutex<Option<Arc<Progress>>>,
    req: Mutex<Option<Request>>,
    req_cv: Condvar,
    latest: AtomicU64,
    result: Mutex<Option<ResultSet>>,
    notify: Notify,
    stop: AtomicBool,
    cmd: Mutex<Option<SyncSender<Cmd>>>,
    tz_offset: AtomicI64,
    search_threads: usize,
    /// Folders never indexed, listed or read (see [`crate::protect`]).
    protected: Vec<String>,
}

/// The engine handle. Dropping it shuts everything down.
pub struct Engine {
    inner: Arc<Inner>,
    threads: Mutex<Vec<JoinHandle<()>>>,
}

impl std::fmt::Debug for Engine {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Engine")
    }
}

/// Writes a file atomically: temp file, flush to disk, rename over target.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension("tmp-write");
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })
}

fn read_limited(path: &Path, max: u64) -> Option<String> {
    let md = std::fs::metadata(path).ok()?;
    if md.len() > max {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

impl Engine {
    /// Starts the engine threads. `notify` is called from engine threads.
    pub fn start(data_dir: PathBuf, settings: Settings, notify: impl Fn(Notice) + Send + Sync + 'static) -> Engine {
        let _ = std::fs::create_dir_all(&data_dir);
        let usage = Usage::load(
            &read_limited(&data_dir.join("usage.tsv"), 4 << 20).unwrap_or_default(),
            &read_limited(&data_dir.join("pins.tsv"), 1 << 20).unwrap_or_default(),
        );
        let apps: Vec<AppEntry> = parse_apps(&read_limited(&data_dir.join("apps.cache"), 8 << 20).unwrap_or_default()).into_iter().map(AppEntry::new).collect();
        let cores = std::thread::available_parallelism().map_or(2, |n| n.get());
        let inner = Arc::new(Inner {
            protected: crate::protect::paths(),
            data_dir,
            settings: RwLock::new(Arc::new(settings)),
            state: RwLock::new(None),
            building: Mutex::new(None),
            apps: RwLock::new(Arc::new(apps)),
            usage: Mutex::new(usage),
            status: Mutex::new(Status::default()),
            #[cfg(windows)]
            progress: Mutex::new(None),
            req: Mutex::new(None),
            req_cv: Condvar::new(),
            latest: AtomicU64::new(0),
            result: Mutex::new(None),
            notify: Box::new(notify),
            stop: AtomicBool::new(false),
            cmd: Mutex::new(None),
            tz_offset: AtomicI64::new(0),
            search_threads: cores.clamp(1, 8),
        });
        let mut threads = Vec::new();
        let i2 = inner.clone();
        if let Ok(t) = std::thread::Builder::new().name("seek-search".into()).spawn(move || search_main(&i2)) {
            threads.push(t);
        }
        let (tx, rx) = sync_channel::<Cmd>(CMD_QUEUE);
        if let Ok(mut g) = inner.cmd.lock() {
            *g = Some(tx.clone());
        }
        let i3 = inner.clone();
        if let Ok(t) = std::thread::Builder::new().name("seek-index".into()).spawn(move || indexer_main(&i3, &rx, &tx)) {
            threads.push(t);
        }
        let e = Engine { inner, threads: Mutex::new(threads) };
        e.send(Cmd::Start);
        e
    }

    fn send(&self, c: Cmd) {
        if let Ok(g) = self.inner.cmd.lock()
            && let Some(tx) = g.as_ref()
        {
            let _ = tx.send(c);
        }
    }

    /// Queues a query; returns its generation. Older queries are cancelled.
    pub fn search(&self, text: &str) -> u64 {
        let generation = self.inner.latest.fetch_add(1, Ordering::SeqCst) + 1;
        if let Ok(mut g) = self.inner.req.lock() {
            *g = Some(Request { generation, text: text.to_string() });
        }
        self.inner.req_cv.notify_one();
        generation
    }

    /// Takes the results for `generation` if they are ready.
    pub fn take_results(&self, generation: u64) -> Option<ResultSet> {
        let mut g = self.inner.result.lock().ok()?;
        if g.as_ref().is_some_and(|r| r.generation == generation) { g.take() } else { None }
    }

    /// Runs a query synchronously (tests and benchmarks).
    pub fn search_now(&self, text: &str) -> ResultSet {
        let generation = self.inner.latest.fetch_add(1, Ordering::SeqCst) + 1;
        compose(&self.inner, &Request { generation, text: text.to_string() })
    }

    /// Current settings.
    pub fn settings(&self) -> Arc<Settings> {
        self.inner.settings.read().map(|g| g.clone()).unwrap_or_default()
    }

    /// Applies new settings (re-indexes if the indexed locations changed).
    pub fn set_settings(&self, s: Settings) {
        let s = Arc::new(s);
        if let Ok(mut g) = self.inner.settings.write() {
            *g = s.clone();
        }
        self.send(Cmd::Settings(s));
    }

    /// Local time-zone offset used for date filters.
    pub fn set_tz_offset(&self, secs: i64) {
        self.inner.tz_offset.store(secs, Ordering::Relaxed);
    }

    /// Replaces the application list and caches it on disk.
    pub fn set_apps(&self, apps: Vec<App>) {
        let text = serialize_apps(&apps);
        let entries: Vec<AppEntry> = apps.into_iter().map(AppEntry::new).collect();
        if let Ok(mut g) = self.inner.apps.write() {
            *g = Arc::new(entries);
        }
        let path = self.inner.data_dir.join("apps.cache");
        if read_limited(&path, 8 << 20).as_deref() != Some(text.as_str()) {
            let _ = write_atomic(&path, text.as_bytes());
        }
    }

    /// Number of known applications.
    pub fn app_count(&self) -> usize {
        self.inner.apps.read().map(|a| a.len()).unwrap_or(0)
    }

    /// Records that `item` was opened for `query` (if history is on).
    pub fn record_open(&self, item: &Item, query: &str) {
        if !self.settings().history || matches!(item.kind, ItemKind::Calc | ItemKind::Web | ItemKind::Info) {
            return;
        }
        let ctx = ParseContext { now: now_unix(), tz_offset: 0 };
        let q = query::parse(query, &ctx);
        if let Ok(mut u) = self.inner.usage.lock() {
            u.record(&item.key, &q.joined_terms(), now_unix());
        }
    }

    /// Removes a result from history.
    pub fn forget(&self, key: &str) {
        if let Ok(mut u) = self.inner.usage.lock() {
            u.forget(key);
        }
        self.flush();
    }

    /// Pins a result.
    pub fn pin(&self, item: &Item) {
        if let Ok(mut u) = self.inner.usage.lock() {
            u.pin(&item.key, &item.title);
        }
        self.flush();
    }

    /// Unpins a result.
    pub fn unpin(&self, key: &str) {
        if let Ok(mut u) = self.inner.usage.lock() {
            u.unpin(key);
        }
        self.flush();
    }

    /// True if a key is pinned.
    pub fn is_pinned(&self, key: &str) -> bool {
        self.inner.usage.lock().is_ok_and(|u| u.is_pinned(key))
    }

    /// Clears history (keeps pins).
    pub fn clear_history(&self) {
        if let Ok(mut u) = self.inner.usage.lock() {
            u.clear_history();
        }
        self.flush();
    }

    /// Writes history and pins if they changed.
    pub fn flush(&self) {
        let (h, p, hs, ps) = match self.inner.usage.lock() {
            Ok(mut u) => {
                let (h, p) = u.take_dirty();
                (h, p, if h { u.serialize_history() } else { String::new() }, if p { u.serialize_pins() } else { String::new() })
            }
            Err(_) => return,
        };
        if h {
            let _ = write_atomic(&self.inner.data_dir.join("usage.tsv"), hs.as_bytes());
        }
        if p {
            let _ = write_atomic(&self.inner.data_dir.join("pins.tsv"), ps.as_bytes());
        }
    }

    /// Rebuilds the file index from scratch.
    pub fn rebuild(&self) {
        self.send(Cmd::Rebuild { force: true });
    }

    /// Pauses or resumes indexing.
    pub fn set_paused(&self, p: bool) {
        self.send(Cmd::Pause(p));
    }

    /// Re-checks indexed folders that were missing (a drive was connected or
    /// the system resumed). A folder that is back is watched again and the
    /// index is reconciled with a background rescan.
    pub fn recheck_roots(&self) {
        self.send(Cmd::Recheck);
    }

    /// Deletes the index and caches, then rebuilds.
    pub fn clear_cache(&self) {
        let _ = std::fs::remove_file(self.inner.data_dir.join("apps.cache"));
        self.send(Cmd::ClearCache);
    }

    /// Index status snapshot.
    pub fn status(&self) -> Status {
        let mut s = self.inner.status.lock().map(|g| g.clone()).unwrap_or_default();
        #[cfg(windows)]
        if let Ok(g) = self.inner.progress.lock()
            && let Some(p) = g.as_ref()
        {
            s.scanned = p.files.load(Ordering::Relaxed);
            s.denied = s.denied.max(p.denied.load(Ordering::Relaxed));
        }
        if let Ok(g) = self.inner.state.read()
            && let Some(st) = g.as_ref()
        {
            s.entries = st.live_count();
        }
        s
    }

    /// Data directory.
    pub fn data_dir(&self) -> &Path {
        &self.inner.data_dir
    }

    /// Stops all threads, persisting history and pending index changes.
    pub fn shutdown(&self) {
        if self.inner.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        self.flush();
        self.send(Cmd::Shutdown);
        self.inner.req_cv.notify_all();
        let threads = self.threads.lock().map(|mut g| std::mem::take(&mut *g)).unwrap_or_default();
        for t in threads {
            let _ = t.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown();
    }
}

// ───────────────────────────── search thread ─────────────────────────────

fn search_main(inner: &Inner) {
    loop {
        let req = {
            let Ok(mut g) = inner.req.lock() else { return };
            loop {
                if inner.stop.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(r) = g.take() {
                    break r;
                }
                g = match inner.req_cv.wait(g) {
                    Ok(g) => g,
                    Err(_) => return,
                };
            }
        };
        let rs = compose(inner, &req);
        if inner.latest.load(Ordering::SeqCst) != req.generation {
            continue; // superseded
        }
        if let Ok(mut g) = inner.result.lock() {
            *g = Some(rs);
        }
        (inner.notify)(Notice::Results(req.generation));
    }
}

fn info_item(text: String, glyph: Glyph, score: i32) -> Item {
    let mut it = Item::new(ItemKind::Info, &text, "", format!("info:{text}"), Action::None, IconKey::Glyph(glyph), score);
    it.title = text;
    it
}

fn query_error_text(e: &QueryError) -> String {
    match e {
        QueryError::InvalidSize(v) => fmt(M::InvalidSize, &[v]),
        QueryError::InvalidDate(v) => fmt(M::InvalidDate, &[v]),
        QueryError::UnknownType(v) => fmt(M::UnknownType, &[v]),
        QueryError::InvalidFolder(v) => fmt(M::InvalidFolder, &[v]),
        QueryError::EmptyFilter(v) => fmt(M::EmptyFilter, &[v]),
    }
}

/// Text matching for small candidate sets (apps, settings, commands).
fn match_small(
    q: &Query,
    joined: Option<&Term>,
    folded: &[u8],
    orig: &str,
    myers: Option<&Myers>,
    fuzzy: bool,
    scratch: &mut Vec<u8>,
) -> Option<(i32, MatchClass)> {
    let terms = &q.terms;
    if terms.is_empty() {
        return None;
    }
    if terms.len() == 1 {
        return match_best(folded, orig.as_bytes(), &terms[0], myers, fuzzy, false, scratch).map(|m| (m.score, m.class));
    }
    // The whole query as one term ("visual studio" in "Visual Studio Code").
    let whole = joined.and_then(|j| match_best(folded, orig.as_bytes(), j, None, fuzzy, false, scratch)).map(|m| (m.score + 30, m.class));
    if whole.is_some_and(|(_, c)| c >= MatchClass::Substring) {
        return whole;
    }
    // Every word somewhere in the name ("rebuild index" in "Rebuild file
    // index"), which beats a loose subsequence match of the whole query.
    let mut sum = 0;
    let mut class = MatchClass::Exact;
    for t in terms {
        let Some(m) = match_contiguous(folded, orig.as_bytes(), t, false) else { return whole };
        sum += m.score;
        class = class.min(m.class);
    }
    Some((sum / terms.len() as i32, class))
}

fn web_item(engine: &websearch::Engine, text: &str, score: i32) -> Option<Item> {
    let url = websearch::build_url(engine, text)?;
    let title = fmt(M::WebSearchFor, &[&engine.name, text.trim()]);
    let mut it = Item::new(
        ItemKind::Web,
        &title,
        &url.clone(),
        format!("web:{}", engine.id),
        Action::Run { target: url, args: String::new() },
        IconKey::Glyph(Glyph::Web),
        score,
    );
    it.title = title;
    Some(it)
}

fn looks_like_path(s: &str) -> bool {
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')) || (s.starts_with("\\\\") && s[2..].contains('\\'))
}

fn file_item(path: String, name: &str, is_dir: bool, size: u64, mtime: i64, score: i32) -> Item {
    let parent = match path.rfind('\\') {
        Some(i) if i > 0 => {
            if i == 2 {
                path[..3].to_string()
            } else {
                path[..i].to_string()
            }
        }
        _ => String::new(),
    };
    let kind = if is_dir { ItemKind::Folder } else { ItemKind::File };
    let mut it = Item::new(kind, name, &parent, path.clone(), Action::Open(path.clone()), IconKey::Path(path, is_dir), score);
    if !is_dir {
        it.size = Some(size);
    }
    it.mtime = Some(mtime);
    it
}

/// Lists a typed directory path, filtered by the partial last component.
fn browse(raw: &str, show_hidden: bool, protected: &[String]) -> Vec<Item> {
    let raw = raw.trim().replace('/', "\\");
    let Some(i) = raw.rfind('\\') else { return Vec::new() };
    let dir = &raw[..=i];
    if crate::protect::is_protected(dir, protected) {
        return Vec::new();
    }
    let frag = fold(&raw[i + 1..]);
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out = Vec::new();
    for e in rd.flatten().take(20_000) {
        let name = e.file_name().to_string_lossy().to_string();
        let f = fold(&name);
        let prefix = f.starts_with(&frag);
        if !frag.is_empty() && !f.contains(&frag) {
            continue;
        }
        let path = format!("{dir}{name}");
        let Ok(md) = e.metadata() else { continue };
        if crate::protect::hides(&path, md.is_dir(), protected) {
            continue;
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if !show_hidden && md.file_attributes() & 0x6 != 0 {
                continue;
            }
        }
        #[cfg(not(windows))]
        let _ = show_hidden;
        let is_dir = md.is_dir();
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        let score = 1500 + if prefix { 100 } else { 0 } + if is_dir { 20 } else { 0 } - (name.len().min(60) as i32);
        out.push(file_item(path, &name, is_dir, md.len(), mtime, score));
        if out.len() >= 200 {
            break;
        }
    }
    out
}

fn resolve_key(inner: &Inner, key: &str, apps: &[AppEntry]) -> Option<Item> {
    if let Some(p) = key.strip_prefix("app:") {
        let a = apps.iter().find(|a| a.app.parsing == p)?;
        return Some(app_item(a, 0));
    }
    if let Some(id) = key.strip_prefix("setting:") {
        let s = SETTINGS.iter().find(|s| s.id == id)?;
        return Some(setting_item(s, 0));
    }
    if key.starts_with("cmd:") {
        return commands(inner).into_iter().find(|(_, k, _)| k == key).map(|(m, k, c)| command_item(m, k, c, 0));
    }
    if looks_like_path(key) {
        let md = std::fs::metadata(key).ok()?;
        if crate::protect::hides(key, md.is_dir(), &inner.protected) {
            return None;
        }
        let name = key.rsplit('\\').next().unwrap_or(key);
        let mtime = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs() as i64);
        return Some(file_item(key.to_string(), name, md.is_dir(), md.len(), mtime, 0));
    }
    None
}

fn app_item(a: &AppEntry, score: i32) -> Item {
    Item::new(
        ItemKind::App,
        &a.app.name,
        tr(M::KindApp),
        format!("app:{}", a.app.parsing),
        Action::Launch { parsing: a.app.parsing.clone(), path: a.app.path.clone() },
        IconKey::App(a.app.parsing.clone()),
        score,
    )
}

fn setting_item(s: &crate::winsettings::WinSetting, score: i32) -> Item {
    Item::new(
        ItemKind::Setting,
        s.name,
        tr(M::KindSetting),
        format!("setting:{}", s.id),
        Action::Run { target: s.target.to_string(), args: s.args.to_string() },
        IconKey::Glyph(Glyph::Settings),
        score,
    )
}

fn commands(inner: &Inner) -> Vec<(M, String, Command)> {
    let paused = inner.status.lock().is_ok_and(|s| s.phase == Phase::Paused);
    let mut v = vec![
        (M::CmdSettings, "cmd:settings".to_string(), Command::Settings),
        (M::CmdRebuild, "cmd:rebuild".to_string(), Command::Rebuild),
        (M::CmdClearHistory, "cmd:clear-history".to_string(), Command::ClearHistory),
        (M::CmdToggleWidget, "cmd:widget".to_string(), Command::ToggleWidget),
        (M::CmdQuit, "cmd:quit".to_string(), Command::Quit),
    ];
    if paused {
        v.push((M::CmdResume, "cmd:resume".to_string(), Command::Resume));
    } else {
        v.push((M::CmdPause, "cmd:pause".to_string(), Command::Pause));
    }
    v
}

fn command_item(m: M, key: String, c: Command, score: i32) -> Item {
    Item::new(ItemKind::Command, tr(m), tr(M::KindCommand), key, Action::Command(c), IconKey::Glyph(Glyph::Seek), score)
}

/// Folders recently found to be outside the index (hidden or system, with
/// those not indexed). Changes inside them are dropped without asking the
/// file system again: under a profile folder, the hidden AppData folder alone
/// can produce thousands of changes a second. Entries expire, so a folder
/// that stops being hidden is picked up again; changes to the folder itself
/// remove its entry.
#[cfg(any(windows, test))]
#[derive(Debug, Default)]
struct Skipped {
    dirs: Vec<(String, Instant)>,
}

#[cfg(any(windows, test))]
impl Skipped {
    const TTL: Duration = Duration::from_secs(30);
    const MAX: usize = 64;

    fn add(&mut self, dir: &str) {
        self.dirs.retain(|(d, t)| t.elapsed() < Self::TTL && !segment::names_equal(d, dir));
        if self.dirs.len() >= Self::MAX {
            self.dirs.remove(0);
        }
        self.dirs.push((dir.to_string(), Instant::now()));
    }

    /// True if `path` is inside (not equal to) a recently skipped folder.
    fn covers(&self, path: &str) -> bool {
        self.dirs.iter().any(|(d, t)| t.elapsed() < Self::TTL && path.len() > d.len() && within(path, d))
    }

    /// Forgets `path` and anything below it (it was renamed or removed).
    fn forget(&mut self, path: &str) {
        self.dirs.retain(|(d, _)| !within(d, path));
    }

    fn clear(&mut self) {
        self.dirs.clear();
    }
}

/// Hides results that the current indexing settings no longer allow.
///
/// The index is replaced only when a rescan for new settings finishes (and
/// never while indexing is paused), so until then it can still hold a folder
/// that was just removed or excluded. Queries filter those out rather than
/// show them.
#[cfg(windows)]
struct Visible {
    cfg: ScanConfig,
}

#[cfg(windows)]
impl Visible {
    /// A filter when `st` was built for other settings than `s`.
    fn needed(inner: &Inner, s: &Settings, st: &IndexState) -> Option<Visible> {
        (st.seg.config_hash() != s.index_config_hash()).then(|| Visible { cfg: scan_config(s, &inner.data_dir) })
    }

    fn allows(&self, path: &str, flags: u8) -> bool {
        if flags & F_ROOT == 0 && ((!self.cfg.index_hidden && flags & F_HIDDEN != 0) || (!self.cfg.index_system && flags & F_SYSTEM != 0)) {
            return false;
        }
        self.cfg.roots.iter().any(|r| within(path, r)) && !self.cfg.path_excluded(path)
    }
}

/// True if `path` is `root` or inside it (`root` may end in a separator, as
/// drive roots do).
#[cfg(any(windows, test))]
fn within(path: &str, root: &str) -> bool {
    let (path, root) = (path.trim_end_matches('\\'), root.trim_end_matches('\\'));
    path.get(..root.len()).is_some_and(|head| segment::names_equal(head, root)) && (path.len() == root.len() || path.as_bytes()[root.len()] == b'\\')
}

#[cfg(not(windows))]
struct Visible;

#[cfg(not(windows))]
impl Visible {
    fn needed(_inner: &Inner, _s: &Settings, _st: &IndexState) -> Option<Visible> {
        None
    }

    fn allows(&self, _path: &str, _flags: u8) -> bool {
        true
    }
}

fn compose(inner: &Inner, req: &Request) -> ResultSet {
    let t0 = Instant::now();
    let s = inner.settings.read().map(|g| g.clone()).unwrap_or_default();
    let now = now_unix();
    let ctx = ParseContext { now, tz_offset: inner.tz_offset.load(Ordering::Relaxed) };
    let q = query::parse(&req.text, &ctx);
    let apps = inner.apps.read().map(|a| a.clone()).unwrap_or_default();
    let mut items: Vec<Item> = Vec::new();
    let mut note = None;
    let cancel = || inner.latest.load(Ordering::Relaxed) != req.generation;

    // Empty query: pins, then recent items.
    if q.is_empty() {
        let (pins, recent) = match inner.usage.lock() {
            Ok(u) => (u.pins().to_vec(), if s.history { u.recent(s.max_results as usize * 2) } else { Vec::new() }),
            Err(_) => (Vec::new(), Vec::new()),
        };
        let mut seen = HashSet::new();
        for (i, p) in pins.iter().enumerate() {
            if let Some(mut it) = resolve_key(inner, &p.key, &apps)
                && seen.insert(it.key.clone())
            {
                it.pinned = true;
                it.score = 10_000 - i as i32;
                items.push(it);
            }
        }
        for (i, k) in recent.iter().enumerate() {
            if items.len() >= MAX_ITEMS {
                break;
            }
            if seen.contains(k) {
                continue;
            }
            if let Some(mut it) = resolve_key(inner, k, &apps) {
                seen.insert(k.clone());
                it.score = 5_000 - i as i32;
                items.push(it);
            }
        }
        return ResultSet { generation: req.generation, query: req.text.clone(), items, micros: t0.elapsed().as_micros() as u64, note };
    }

    for e in &q.errors {
        items.push(info_item(query_error_text(e), Glyph::Warning, 20_000));
    }

    // Explicit web search.
    if let Some(w) = &q.web {
        if s.provider_web && !w.text.trim().is_empty() {
            let engine = w.engine.and_then(websearch::builtin).unwrap_or_else(|| s.engine());
            if let Some(it) = web_item(&engine, &w.text, 15_000) {
                items.push(it);
            }
        }
        return finish(inner, &s, &q, items, req, t0, note);
    }

    // Calculator and conversions.
    if s.provider_calc {
        let txt = q.calc_text.as_str();
        if let Some(c) = calc::convert(txt) {
            let v = calc::format_number(c.value, false);
            let title = format!("{} {}", calc::format_number(c.value, true), c.to_symbol);
            let sub = format!("{} {} = {} {}", calc::format_number(c.input, true), c.from_symbol, calc::format_number(c.value, true), c.to_symbol);
            items.push(Item::new(ItemKind::Calc, &title, &sub, "calc".into(), Action::Copy(v), IconKey::Glyph(Glyph::Calculator), 15_000));
        } else if (q.calc_only || !calc::looks_like_identifier(txt))
            && let Some(v) = calc::evaluate(txt)
        {
            let title = format!("= {}", calc::format_number(v, true));
            items.push(Item::new(
                ItemKind::Calc,
                &title,
                txt,
                "calc".into(),
                Action::Copy(calc::format_number(v, false)),
                IconKey::Glyph(Glyph::Calculator),
                15_000,
            ));
        } else if q.calc_only && !txt.is_empty() {
            items.push(info_item(tr(M::InvalidExpression).into(), Glyph::Calculator, 15_000));
        }
    }
    if q.calc_only {
        return finish(inner, &s, &q, items, req, t0, note);
    }

    let joined = (q.terms.len() > 1).then(|| Term::new(&q.joined_terms(), false));
    let myers = (s.fuzzy && q.terms.len() == 1 && !q.terms[0].exact).then(|| Myers::new(&q.terms[0].text)).flatten();
    let mut scratch = Vec::new();
    let only_names = !q.has_file_filters() && q.excludes.is_empty();

    // Seek commands.
    if s.provider_commands && q.kind == Kind::Any && only_names {
        for (m, key, c) in commands(inner) {
            let name = tr(m);
            let f = fold(name);
            if let Some((sc, class)) = match_small(&q, joined.as_ref(), f.as_bytes(), name, myers.as_ref(), s.fuzzy, &mut scratch)
                && class >= MatchClass::Substring
            {
                items.push(command_item(m, key, c, sc + 60));
            }
        }
    }

    // Windows settings.
    if s.provider_settings && matches!(q.kind, Kind::Any | Kind::Setting) && only_names {
        for ws in SETTINGS {
            let f = fold(ws.name);
            let mut best = match_small(&q, joined.as_ref(), f.as_bytes(), ws.name, myers.as_ref(), s.fuzzy, &mut scratch).map(|x| x.0);
            for kw in ws.keywords.split(' ') {
                if let Some((sc, class)) = match_small(&q, None, kw.as_bytes(), kw, None, false, &mut scratch)
                    && class >= MatchClass::Prefix
                {
                    best = Some(best.map_or(sc - 80, |b: i32| b.max(sc - 80)));
                }
            }
            if q.terms.len() > 1 && best.is_none() {
                // Every term must appear in the name or keywords.
                let hay = format!("{} {}", f, ws.keywords);
                if q.terms.iter().all(|t| t.is_in(hay.as_bytes())) {
                    best = Some(500);
                }
            }
            if let Some(sc) = best {
                let mut it = setting_item(ws, sc + 120);
                it.highlight = highlight(&it.title, &q.terms);
                items.push(it);
            }
        }
    }

    // Applications.
    let mut app_paths: HashSet<String> = HashSet::new();
    if s.provider_apps && matches!(q.kind, Kind::Any | Kind::App) && only_names {
        for a in apps.iter() {
            if let Some(p) = &a.app.path {
                app_paths.insert(p.to_lowercase());
            }
            let mut best = match_small(&q, joined.as_ref(), &a.folded, &a.app.name, myers.as_ref(), s.fuzzy, &mut scratch).map(|x| x.0);
            if q.terms.len() == 1 {
                for kw in &a.keywords {
                    if let Some(m) = match_contiguous(kw, kw, &q.terms[0], false)
                        && m.class >= MatchClass::Prefix
                    {
                        let sc = m.score - 40;
                        best = Some(best.map_or(sc, |b| b.max(sc)));
                    }
                }
            }
            if let Some(sc) = best {
                let mut it = app_item(a, sc + 250);
                it.highlight = highlight(&it.title, &q.terms);
                items.push(it);
            }
        }
    } else if s.provider_apps {
        for a in apps.iter() {
            if let Some(p) = &a.app.path {
                app_paths.insert(p.to_lowercase());
            }
        }
    }

    // Typed folder paths.
    if s.provider_files && looks_like_path(req.text.trim()) {
        items.extend(browse(&req.text, s.show_hidden_results, &inner.protected));
    }

    // Files and folders from the index.
    if s.provider_files
        && q.content.is_none()
        && !matches!(q.kind, Kind::App | Kind::Setting)
        && (!q.terms.is_empty() || q.has_file_filters())
        && !looks_like_path(req.text.trim())
    {
        let limit = (s.max_results as usize * 3).clamp(10, 60);
        let mut file_items = Vec::new();
        let state = inner.state.read().ok();
        if let Some(Some(st)) = state.as_deref() {
            let scope: Vec<u32> = q.in_dirs.iter().filter_map(|d| st.lookup(d)).collect();
            if q.in_dirs.is_empty() || !scope.is_empty() {
                let visible = Visible::needed(inner, &s, st);
                // Ask for more while filtering, so hidden hits do not leave the list short.
                let limit = if visible.is_some() { limit * 4 } else { limit };
                let plan = make_plan(&q, &s, scope, limit, now);
                let found = isearch::search(Source::State(st), &plan, inner.search_threads, &cancel);
                for h in found.hits {
                    let m = st.meta(h.id);
                    let path = st.path(h.id);
                    if visible.as_ref().is_some_and(|v| !v.allows(&path, m.flags)) {
                        continue;
                    }
                    let name = st.name(h.id);
                    let mut it = file_item(path, name, m.flags & F_DIR != 0, m.size, m.mtime, h.score);
                    if m.flags & F_ROOT != 0 {
                        it.title = it.key.clone();
                    }
                    file_items.push(it);
                }
            }
        } else {
            drop(state);
            let table = inner.building.lock().ok().and_then(|g| g.clone());
            if let Some(t) = table
                && let Ok(mt) = t.lock()
            {
                let scope = isearch::resolve_scope_mem(&mt, &q.in_dirs);
                if q.in_dirs.is_empty() || !scope.is_empty() {
                    let plan = make_plan(&q, &s, scope, limit, now);
                    let src = Source::Mem(&mt);
                    let found = isearch::search(src, &plan, inner.search_threads, &cancel);
                    for h in found.hits {
                        let m = mt.columns().meta(h.id as usize);
                        file_items.push(file_item(src.path(h.id), src.name(h.id), m.is_dir(), m.size, m.mtime, h.score));
                    }
                }
            }
        }
        for mut it in file_items {
            if it.kind == ItemKind::File && app_paths.contains(&it.key.to_lowercase()) {
                continue; // The application result already covers it.
            }
            it.highlight = highlight(&it.title, &q.terms);
            items.push(it);
        }
        let st = inner.status.lock().map(|g| g.clone()).unwrap_or_default();
        match st.phase {
            Phase::Building => {
                #[cfg(windows)]
                let n = inner.progress.lock().ok().and_then(|g| g.as_ref().map(|p| p.files.load(Ordering::Relaxed))).unwrap_or(0);
                #[cfg(not(windows))]
                let n = 0u64;
                note = Some(fmt(M::IndexingProgress, &[&group(n)]));
            }
            Phase::Paused => note = Some(tr(M::IndexingPaused).to_string()),
            Phase::NoRoots => note = Some(tr(M::IndexEmptyHint).to_string()),
            _ => {}
        }
    }

    if let Some(word) = &q.content {
        if !s.content_search {
            items.push(info_item(tr(M::ContentSearchOff).into(), Glyph::Info, 14_000));
        } else if s.provider_files {
            let (found, limited) = content_items(inner, &q, &s, word, now, &cancel);
            items.extend(found);
            if let Some(n) = limited {
                note = Some(fmt(M::ContentLimited, &[&group(n)]));
            }
        }
    }

    finish(inner, &s, &q, items, req, t0, note)
}

fn group(n: u64) -> String {
    let s = n.to_string();
    let mut o = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            o.push(',');
        }
        o.push(c);
    }
    o
}

/// Searches inside candidate text files. Returns the matches and, when a
/// limit stopped the search early, how many files were read.
fn content_items(inner: &Inner, q: &Query, s: &Settings, word: &str, now: i64, cancel: &(dyn Fn() -> bool + Sync)) -> (Vec<Item>, Option<u64>) {
    let Some(needle) = content::Needle::new(word) else { return (Vec::new(), None) };
    let limits = content::Limits { max_file_bytes: u64::from(s.content_max_kb.clamp(16, 65_536)) * 1024, ..Default::default() };
    let exts: Vec<Vec<u8>> =
        if q.exts.is_empty() { s.content_exts.iter().map(|e| fold(e.trim_start_matches('.')).into_bytes()).collect() } else { q.exts.clone() };
    let state = inner.state.read().ok();
    let Some(Some(st)) = state.as_deref() else { return (Vec::new(), None) };
    let scope: Vec<u32> = q.in_dirs.iter().filter_map(|d| st.lookup(d)).collect();
    if !q.in_dirs.is_empty() && scope.is_empty() {
        return (Vec::new(), None);
    }
    let visible = Visible::needed(inner, s, st);
    let mut plan = make_plan(q, s, scope, limits.max_files, now);
    plan.exts = &exts;
    plan.kind = Kind::File;
    let found = isearch::search(Source::State(st), &plan, inner.search_threads, cancel);
    let t0 = Instant::now();
    let (mut total, mut checked) = (0u64, 0u64);
    let mut out = Vec::new();
    let mut limited = found.hits.len() >= limits.max_files;
    for (i, h) in found.hits.iter().enumerate() {
        if cancel() {
            break;
        }
        if t0.elapsed().as_millis() as u64 > limits.max_millis || total > limits.max_total_bytes || out.len() >= MAX_ITEMS {
            limited = true;
            break;
        }
        let m = st.meta(h.id);
        // Cloud placeholders are never read: reading one downloads it.
        if m.flags & (F_DIR | F_OFFLINE) != 0 || m.size > limits.max_file_bytes {
            continue;
        }
        let path = st.path(h.id);
        if visible.as_ref().is_some_and(|v| !v.allows(&path, m.flags)) {
            continue;
        }
        let (c, n) = content::file_contains(Path::new(&path), &needle, limits.max_file_bytes);
        total += n;
        checked += 1;
        if c == content::Check::Match {
            let score = 3_000 - i.min(2_000) as i32;
            out.push(file_item(path, st.name(h.id), false, m.size, m.mtime, score));
        }
    }
    (out, limited.then_some(checked))
}

fn make_plan<'q>(q: &'q Query, s: &Settings, scope: Vec<u32>, limit: usize, now: i64) -> Plan<'q> {
    Plan {
        terms: &q.terms,
        excludes: &q.excludes,
        exts: &q.exts,
        kind: q.kind,
        path_terms: &q.path_terms,
        scope,
        size: q.size,
        date: q.date,
        show_hidden: s.show_hidden_results,
        fuzzy: s.fuzzy,
        limit,
        now,
    }
}

fn finish(inner: &Inner, s: &Settings, q: &Query, mut items: Vec<Item>, req: &Request, t0: Instant, note: Option<String>) -> ResultSet {
    let now = now_unix();
    let qf = q.joined_terms();
    if let Ok(u) = inner.usage.lock() {
        for it in &mut items {
            if matches!(it.kind, ItemKind::Info | ItemKind::Calc | ItemKind::Web) {
                continue;
            }
            if s.history {
                it.score += u.boost(&it.key, now) + u.learned(&qf, &it.key, now);
            }
            if u.is_pinned(&it.key) {
                it.pinned = true;
                it.score += 80;
            }
        }
    }
    // Deduplicate by key, keeping the best score.
    items.sort_by(|a, b| a.key.cmp(&b.key).then(b.score.cmp(&a.score)));
    items.dedup_by(|a, b| a.key == b.key);
    items.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(a.kind.rank().cmp(&b.kind.rank()))
            .then_with(|| crate::results::natural_cmp(&a.title, &b.title))
            .then_with(|| a.key.cmp(&b.key))
    });
    items.truncate(MAX_ITEMS);
    // Web fallback goes last.
    if s.provider_web && s.web_fallback && q.web.is_none() && !q.calc_only && !q.terms.is_empty() && !q.has_file_filters() {
        let text: String = q.raw.trim().to_string();
        if let Some(it) = web_item(&s.engine(), &text, -1_000) {
            if items.len() >= MAX_ITEMS {
                items.pop();
            }
            items.push(it);
        }
    }
    ResultSet { generation: req.generation, query: req.text.clone(), items, micros: t0.elapsed().as_micros() as u64, note }
}

// ───────────────────────────── indexer thread ─────────────────────────────

fn index_files(dir: &Path) -> Vec<(u64, PathBuf)> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if let Some(g) = name.strip_prefix("index.").and_then(|r| r.strip_suffix(".seek")).and_then(|g| g.parse::<u64>().ok()) {
                v.push((g, e.path()));
            } else if name.starts_with("index.") && (name.ends_with(".tmp") || name.ends_with(".tmp-write")) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    v.sort_by_key(|(g, _)| *g);
    v
}

fn set_status(inner: &Inner, f: impl FnOnce(&mut Status)) {
    if let Ok(mut g) = inner.status.lock() {
        f(&mut g);
    }
    (inner.notify)(Notice::Status);
}

#[cfg(windows)]
fn scan_config(s: &Settings, data_dir: &Path) -> ScanConfig {
    let protected = crate::protect::paths();
    let mut ex = s.exclude_paths.clone();
    ex.push(data_dir.to_string_lossy().trim_end_matches('\\').to_string());
    ex.extend(protected.iter().cloned());
    let mut roots = scan::dedupe_roots(&s.index_roots);
    roots.retain(|r| !crate::protect::is_protected(r, &protected));
    ScanConfig {
        roots,
        exclude_paths: ex,
        exclude_names: s.exclude_names.clone(),
        index_hidden: s.index_hidden,
        index_system: s.index_system,
        follow_links: s.follow_links,
        threads: 0,
        background: false,
    }
}

#[cfg(windows)]
struct Indexer<'a> {
    inner: &'a Inner,
    tx: SyncSender<Cmd>,
    settings: Arc<Settings>,
    cfg: ScanConfig,
    watcher: Option<Watcher>,
    scan_ctl: Option<Arc<Control>>,
    scan_thread: Option<JoinHandle<()>>,
    replay: Vec<FsEvent>,
    replay_overflow: bool,
    pending_old: Option<(usize, String)>,
    generation: u64,
    paused: bool,
    gate: Arc<WatchGate>,
    /// Incremented whenever the watcher stops, so messages still queued from
    /// an earlier watcher (whose root numbers may differ) are ignored.
    watch_epoch: u64,
    /// After a failed compaction (disk full, …), when to try again.
    compact_retry: Option<Instant>,
    skipped: Skipped,
}

#[cfg(windows)]
impl Indexer<'_> {
    fn hash(&self) -> u64 {
        self.settings.index_config_hash()
    }

    fn load_existing(&mut self) -> bool {
        let files = index_files(&self.inner.data_dir);
        let mut loaded = false;
        for (g, p) in files.iter().rev() {
            if loaded {
                let _ = std::fs::remove_file(p);
                continue;
            }
            match Segment::open(p) {
                Ok(seg) if seg.config_hash() == self.hash() => {
                    let bytes = seg.byte_len() as u64;
                    let created = seg.created();
                    let st = IndexState::new(Arc::new(seg));
                    let n = st.live_count();
                    if let Ok(mut w) = self.inner.state.write() {
                        *w = Some(st);
                    }
                    self.generation = *g;
                    set_status(self.inner, |s| {
                        s.phase = Phase::Ready;
                        s.entries = n;
                        s.file_bytes = bytes;
                        s.updated = created;
                    });
                    loaded = true;
                }
                Ok(_) => {
                    let _ = std::fs::remove_file(p); // built for other locations
                }
                Err(e) => {
                    set_status(self.inner, |s| s.error = Some(format!("{e}")));
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        loaded
    }

    fn start_watcher(&mut self) {
        self.stop_watcher();
        if self.paused || self.cfg.roots.is_empty() {
            return;
        }
        let tx = self.tx.clone();
        let gate = self.gate.clone();
        self.watch_epoch += 1;
        let epoch = self.watch_epoch;
        match Watcher::start(self.cfg.roots.clone(), move |m| gate.forward(&tx, Cmd::Watch(epoch, m))) {
            Ok(w) => {
                self.watcher = Some(w);
                set_status(self.inner, |s| s.watching = true);
            }
            Err(e) => set_status(self.inner, |s| s.error = Some(format!("watcher: {e}"))),
        }
    }

    fn stop_watcher(&mut self) {
        if let Some(w) = self.watcher.take() {
            w.stop();
            self.watch_epoch += 1;
            set_status(self.inner, |s| s.watching = false);
        }
    }

    /// Changes were not delivered (kernel buffer overflow or a dropped
    /// batch): rescan, or rescan again after the running scan, which may
    /// already have passed the folders that changed.
    fn events_lost(&mut self) {
        if self.scan_thread.is_some() {
            self.replay_overflow = true;
        } else {
            self.start_scan(false);
        }
    }

    /// Watches and rescans indexed folders that were missing and are back.
    fn recheck_roots(&mut self) {
        if self.paused || self.cfg.roots.is_empty() {
            return;
        }
        let missing = self.inner.status.lock().map(|s| s.missing_roots.clone()).unwrap_or_default();
        let back: Vec<String> = missing
            .into_iter()
            .filter(|m| self.cfg.roots.iter().any(|r| segment::names_equal(r, m)) && !crate::watch::is_removing(m) && scan::stat(m).is_some_and(|x| x.is_dir()))
            .collect();
        if back.is_empty() {
            return;
        }
        crate::trace::event(format_args!("{} missing folder(s) are back: watching and rescanning", back.len()));
        set_status(self.inner, |s| s.missing_roots.retain(|m| !back.contains(m)));
        self.start_watcher();
        self.events_lost();
    }

    /// Records that root number `r` cannot be watched or read now.
    fn root_missing(&mut self, r: usize) {
        let root = self.cfg.roots.get(r).cloned().unwrap_or_default();
        set_status(self.inner, |s| {
            if !s.missing_roots.contains(&root) {
                s.missing_roots.push(root);
            }
        });
    }

    fn cancel_scan(&mut self) {
        if let Some(c) = self.scan_ctl.take() {
            c.cancel();
        }
        if let Some(t) = self.scan_thread.take() {
            let _ = t.join();
        }
        if let Ok(mut b) = self.inner.building.lock() {
            *b = None;
        }
        if let Ok(mut p) = self.inner.progress.lock() {
            *p = None;
        }
        self.replay.clear();
        self.replay_overflow = false;
    }

    fn start_scan(&mut self, force: bool) {
        self.cancel_scan();
        if self.paused || self.cfg.roots.is_empty() {
            return;
        }
        let first = self.inner.state.read().map(|g| g.is_none()).unwrap_or(true);
        let mut cfg = self.cfg.clone();
        // A drive Windows is removing is left alone: opening it would stop
        // the eject. It is scanned again if the removal fails.
        cfg.roots.retain(|r| !crate::watch::is_removing(r));
        if cfg.roots.is_empty() {
            set_status(self.inner, |s| s.scanning = false);
            return;
        }
        cfg.background = !first && !force;
        let table = Arc::new(Mutex::new(MemTable::new()));
        let ctl = Arc::new(Control::default());
        let progress = Arc::new(Progress::default());
        if first && let Ok(mut b) = self.inner.building.lock() {
            *b = Some(table.clone());
        }
        if let Ok(mut p) = self.inner.progress.lock() {
            *p = Some(progress.clone());
        }
        self.scan_ctl = Some(ctl.clone());
        let tx = self.tx.clone();
        let hash = self.hash();
        crate::trace::event(format_args!(
            "scan started ({})",
            if first {
                "first"
            } else if force {
                "settings changed"
            } else {
                "background check"
            }
        ));
        set_status(self.inner, |s| {
            s.scanning = true;
            if first {
                s.phase = Phase::Building;
            }
        });
        self.scan_thread = std::thread::Builder::new()
            .name("seek-scan".into())
            .spawn(move || {
                let stats = scan::scan(&cfg, &table, &progress, &ctl);
                let _ = tx.send(Cmd::ScanDone { table, stats, hash, force });
            })
            .ok();
    }

    fn install(&mut self, mt: &MemTable, hash: u64, force: bool) -> Result<(), String> {
        let current = self.inner.state.read().ok().and_then(|g| g.as_ref().map(|s| (s.seg.payload_crc(), s.seg.config_hash())));
        if !force
            && let Some((crc, h)) = current
            && h == hash
            && segment::write(mt, None, hash, now_unix()).map_err(|e| e.to_string())?.payload_crc == crc
        {
            // Identical to what is stored: nothing to write. Events seen
            // during the scan are already applied to the live state.
            crate::trace::event(format_args!("index unchanged ({} entries): nothing written", mt.len()));
            return Ok(());
        }
        let g = self.generation + 1;
        let path = self.inner.data_dir.join(format!("index.{g}.seek"));
        segment::write(mt, Some(&path), hash, now_unix()).map_err(|e| e.to_string())?;
        let seg = Segment::open(&path).map_err(|e| e.to_string())?;
        let bytes = seg.byte_len() as u64;
        let mut st = IndexState::new(Arc::new(seg));
        let mut scans = Vec::new();
        for ev in self.replay.drain(..) {
            scans.extend(st.apply(&ev).scan);
        }
        let n = st.live_count();
        let old = self.inner.state.write().ok().and_then(|mut w| w.replace(st));
        drop(old); // unmaps the previous segment
        for (og, p) in index_files(&self.inner.data_dir) {
            if og != g {
                let _ = std::fs::remove_file(p);
            }
        }
        self.generation = g;
        crate::trace::event(format_args!("index written: generation {g}, {n} entries, {bytes} bytes"));
        set_status(self.inner, |s| {
            s.phase = Phase::Ready;
            s.entries = n;
            s.file_bytes = bytes;
            s.updated = now_unix();
        });
        for d in scans {
            self.scan_dir(&d);
        }
        Ok(())
    }

    /// Folds pending changes into a new segment. The segment keeps the
    /// settings fingerprint of the index it came from: after a settings
    /// change it still holds what the old settings indexed, so it must not
    /// be labelled with the new fingerprint (it would then be loaded at the
    /// next start as if it matched them).
    fn compact(&mut self) {
        let (mt, hash) = match self.inner.state.read() {
            Ok(g) => match g.as_ref() {
                Some(st) if !st.delta.is_clean() => (st.to_memtable(), st.seg.config_hash()),
                _ => return,
            },
            Err(_) => return,
        };
        let saved = std::mem::take(&mut self.replay);
        match self.install(&mt, hash, true) {
            Ok(()) => self.compact_retry = None,
            Err(e) => {
                // Do not retry on every batch of changes (a full disk would
                // make each one serialise the whole index again).
                self.compact_retry = Some(Instant::now() + Duration::from_secs(60));
                set_status(self.inner, |s| s.error = Some(e));
            }
        }
        self.replay = saved;
    }

    fn scan_dir(&mut self, dir: &str) {
        if self.cfg.path_excluded(dir) {
            return;
        }
        if let Some(m) = scan::stat(dir)
            && ((!self.cfg.index_hidden && m.flags & F_HIDDEN != 0) || (!self.cfg.index_system && m.flags & F_SYSTEM != 0))
        {
            self.skipped.add(dir);
            return;
        }
        let ctl = Control::default();
        let sub = scan::scan_subtree(&self.cfg, dir, &ctl);
        if let Ok(mut g) = self.inner.state.write()
            && let Some(st) = g.as_mut()
        {
            st.graft(dir, &sub);
        }
    }

    fn convert(&mut self, root: usize, changes: Vec<crate::watch::RawChange>) -> Vec<FsEvent> {
        let Some(rp) = self.cfg.roots.get(root).cloned() else { return Vec::new() };
        let mut out = Vec::new();
        for c in changes {
            let path = crate::index::join_path([rp.as_str(), c.rel.as_str()].into_iter());
            let skip_meta = |m: &crate::index::Meta| (!self.cfg.index_hidden && m.flags & F_HIDDEN != 0) || (!self.cfg.index_system && m.flags & F_SYSTEM != 0);
            if self.skipped.covers(&path) {
                if c.action == WAction::RenamedOld {
                    self.pending_old = None;
                }
                continue;
            }
            match c.action {
                WAction::RenamedOld => {
                    self.skipped.forget(&path);
                    self.pending_old = Some((root, path));
                    continue;
                }
                WAction::RenamedNew => {
                    let from = self.pending_old.take().filter(|(r, _)| *r == root).map(|(_, p)| p);
                    let meta = c.meta.or_else(|| scan::stat(&path));
                    let excluded = self.cfg.path_excluded(&path)
                        || meta
                            .as_ref()
                            .is_some_and(|m| skip_meta(m) || (!m.is_dir() && crate::protect::is_secret_file(path.rsplit('\\').next().unwrap_or(&path))));
                    match (from, excluded) {
                        (Some(f), false) => out.push(FsEvent::Rename { from: f, to: path, meta }),
                        (Some(f), true) => out.push(FsEvent::Remove { path: f }),
                        (None, false) => {
                            if let Some(m) = meta {
                                out.push(FsEvent::Upsert { path, meta: m });
                            }
                        }
                        (None, true) => {}
                    }
                }
                WAction::Removed => {
                    self.skipped.forget(&path);
                    out.push(FsEvent::Remove { path });
                }
                WAction::Added | WAction::Modified => {
                    if self.cfg.path_excluded(&path) {
                        continue;
                    }
                    let Some(m) = c.meta.or_else(|| scan::stat(&path)) else { continue };
                    if skip_meta(&m) || (c.action == WAction::Modified && m.is_dir()) || crate::protect::hides(&path, m.is_dir(), &[]) {
                        continue;
                    }
                    out.push(FsEvent::Upsert { path, meta: m });
                }
            }
        }
        out
    }

    fn apply_events(&mut self, evs: Vec<FsEvent>) {
        if evs.is_empty() {
            return;
        }
        if self.scan_thread.is_some() {
            if self.replay.len() + evs.len() > 500_000 {
                self.replay_overflow = true;
                self.replay.clear();
            } else if !self.replay_overflow {
                self.replay.extend(evs.iter().cloned());
            }
        }
        let mut scans = Vec::new();
        let mut weight = 0;
        let mut base = 0;
        if let Ok(mut g) = self.inner.state.write()
            && let Some(st) = g.as_mut()
        {
            for ev in &evs {
                scans.extend(st.apply(ev).scan);
            }
            weight = st.delta.weight();
            base = st.seg.len() as usize;
        }
        for d in scans {
            self.scan_dir(&d);
        }
        if self.scan_thread.is_none() && weight > (base / 8).max(50_000) && self.compact_retry.is_none_or(|t| Instant::now() >= t) {
            self.compact();
        }
    }

    fn handle(&mut self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Start => {
                self.paused = self.settings.index_paused;
                let have = self.load_existing();
                if self.cfg.roots.is_empty() {
                    set_status(self.inner, |s| s.phase = Phase::NoRoots);
                    return true;
                }
                if self.paused {
                    set_status(self.inner, |s| s.phase = Phase::Paused);
                    return true;
                }
                self.start_watcher();
                if !have || self.settings.rescan_on_startup {
                    self.start_scan(false);
                }
            }
            Cmd::Rebuild { force } => {
                if !self.paused {
                    self.start_scan(force);
                }
            }
            Cmd::ClearCache => {
                self.cancel_scan();
                if let Ok(mut w) = self.inner.state.write() {
                    *w = None;
                }
                for (_, p) in index_files(&self.inner.data_dir) {
                    let _ = std::fs::remove_file(p);
                }
                self.generation = 0;
                set_status(self.inner, |s| {
                    s.entries = 0;
                    s.file_bytes = 0;
                    s.phase = Phase::Building;
                });
                self.start_scan(true);
            }
            Cmd::Pause(p) => {
                if p == self.paused {
                    return true;
                }
                self.paused = p;
                if p {
                    self.cancel_scan();
                    self.stop_watcher();
                    set_status(self.inner, |s| {
                        s.phase = Phase::Paused;
                        s.scanning = false;
                    });
                } else {
                    let ready = self.inner.state.read().is_ok_and(|g| g.is_some());
                    set_status(self.inner, |s| s.phase = if ready { Phase::Ready } else { Phase::Building });
                    self.start_watcher();
                    self.start_scan(false);
                }
            }
            Cmd::Settings(s) => {
                self.skipped.clear();
                let old_hash = self.hash();
                self.settings = s;
                self.cfg = scan_config(&self.settings, &self.inner.data_dir);
                if self.settings.index_paused != self.paused {
                    return self.handle(Cmd::Pause(self.settings.index_paused));
                }
                if self.hash() != old_hash {
                    if self.cfg.roots.is_empty() {
                        self.cancel_scan();
                        self.stop_watcher();
                        if let Ok(mut w) = self.inner.state.write() {
                            *w = None;
                        }
                        set_status(self.inner, |s| s.phase = Phase::NoRoots);
                    } else if !self.paused {
                        self.start_watcher();
                        self.start_scan(true);
                    }
                }
            }
            Cmd::Watch(epoch, _) if epoch != self.watch_epoch => {}
            Cmd::Watch(_, m) => match m {
                WatchMsg::Changes(c) => {
                    let root = c.first().map_or(0, |x| x.root);
                    let evs = self.convert(root, c);
                    self.apply_events(evs);
                }
                WatchMsg::Overflow(_) => {
                    crate::trace::event(format_args!("change notifications overflowed"));
                    self.events_lost();
                }
                WatchMsg::Lost(r) => self.root_missing(r),
                WatchMsg::Released(r) => {
                    crate::trace::event(format_args!("device removal requested: released root {r}"));
                    self.root_missing(r);
                    if self.scan_thread.is_some() {
                        // The running scan may be reading that drive: stop it
                        // and start again without it.
                        self.start_scan(false);
                    }
                }
                WatchMsg::Restored(r) => {
                    crate::trace::event(format_args!("device removal cancelled: watching root {r} again"));
                    if let Some(root) = self.cfg.roots.get(r).cloned() {
                        set_status(self.inner, |s| s.missing_roots.retain(|m| !segment::names_equal(m, &root)));
                    }
                    // Changes made while it was not watched were not seen.
                    self.events_lost();
                }
            },
            Cmd::Recheck => self.recheck_roots(),
            Cmd::ScanDone { table, stats, hash, force } => {
                self.skipped.clear();
                crate::trace::event(format_args!(
                    "scan finished: {} entries in {} ms, {} denied{}",
                    table.lock().map_or(0, |t| t.len()),
                    stats.millis,
                    stats.denied,
                    if stats.cancelled { ", cancelled" } else { "" }
                ));
                self.scan_ctl = None;
                if let Some(t) = self.scan_thread.take() {
                    let _ = t.join();
                }
                if let Ok(mut p) = self.inner.progress.lock() {
                    *p = None;
                }
                if !stats.cancelled && hash == self.hash() {
                    // Queries keep using the scanned table until the new
                    // segment is live (they wait on its lock while it is
                    // written, rather than seeing an empty index).
                    let result = match table.lock() {
                        Ok(mt) => self.install(&mt, hash, force),
                        Err(_) => Err("scan table poisoned".into()),
                    };
                    if let Ok(mut b) = self.inner.building.lock() {
                        *b = None;
                    }
                    drop(table);
                    if let Err(e) = result {
                        set_status(self.inner, |s| s.error = Some(e));
                    }
                    let overflow = std::mem::take(&mut self.replay_overflow);
                    self.replay.clear();
                    set_status(self.inner, |s| {
                        s.scanning = false;
                        s.denied = stats.denied;
                        s.missing_roots = stats.missing_roots.clone();
                        // Roots left out of the scan because their device is
                        // being removed are still missing.
                        for r in self.cfg.roots.iter().filter(|r| crate::watch::is_removing(r)) {
                            if !s.missing_roots.contains(r) {
                                s.missing_roots.push(r.clone());
                            }
                        }
                        s.last_scan_ms = stats.millis;
                    });
                    if overflow {
                        self.start_scan(false);
                    }
                } else if let Ok(mut b) = self.inner.building.lock() {
                    *b = None;
                }
            }
            Cmd::Shutdown => {
                self.stop_watcher();
                self.cancel_scan();
                self.compact();
                return false;
            }
        }
        true
    }
}

#[cfg(windows)]
fn indexer_main(inner: &Inner, rx: &Receiver<Cmd>, tx: &SyncSender<Cmd>) {
    let settings = inner.settings.read().map(|g| g.clone()).unwrap_or_default();
    let cfg = scan_config(&settings, &inner.data_dir);
    let mut ix = Indexer {
        inner,
        tx: tx.clone(),
        settings,
        cfg,
        watcher: None,
        scan_ctl: None,
        scan_thread: None,
        replay: Vec::new(),
        replay_overflow: false,
        pending_old: None,
        generation: 0,
        paused: false,
        gate: Arc::new(WatchGate::default()),
        watch_epoch: 0,
        compact_retry: None,
        skipped: Skipped::default(),
    };
    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, Cmd::Watch(..)) {
            ix.gate.received();
        }
        if !ix.handle(cmd) {
            break;
        }
        if ix.gate.take_lost() {
            crate::trace::event(format_args!("change batches dropped: queue full"));
            ix.events_lost();
        }
    }
    ix.stop_watcher();
    ix.cancel_scan();
}

#[cfg(not(windows))]
fn indexer_main(_inner: &Inner, rx: &Receiver<Cmd>, _tx: &SyncSender<Cmd>) {
    while let Ok(cmd) = rx.recv() {
        if matches!(cmd, Cmd::Shutdown) {
            break;
        }
    }
}

#[cfg(test)]
mod queue_tests {
    use super::*;

    /// The watcher's sends never block, however full the queue is, and the
    /// indexer learns that batches were lost.
    #[test]
    fn watcher_forwarding_never_blocks() {
        let gate = WatchGate::default();
        let (tx, rx) = sync_channel::<u32>(CMD_QUEUE);
        for i in 0..(WATCH_QUEUE as u32 * 3) {
            gate.forward(&tx, i);
        }
        assert_eq!(rx.try_iter().count(), WATCH_QUEUE, "at most WATCH_QUEUE batches wait");
        assert!(gate.take_lost());
        assert!(!gate.take_lost(), "reported once");
        // A notice the gate never counted (as from a test) cannot wrap it.
        let spare = WatchGate::default();
        spare.received();
        assert_eq!(spare.pending.load(Ordering::Acquire), 0);
        // Receiving frees the slots again.
        for _ in 0..WATCH_QUEUE {
            gate.received();
        }
        gate.forward(&tx, 7);
        assert_eq!(rx.try_recv(), Ok(7));
        assert!(!gate.take_lost());
        // A queue smaller than the bound (full of other commands) is not
        // waited on either.
        let gate = WatchGate::default();
        let (tx, rx) = sync_channel::<u32>(4);
        for i in 0..10 {
            gate.forward(&tx, i);
        }
        assert_eq!(gate.pending.load(Ordering::Acquire), 4);
        assert!(gate.take_lost());
        drop(rx);
        gate.forward(&tx, 1);
        assert!(gate.take_lost(), "a closed queue counts as lost, not as a hang");
    }

    #[test]
    fn skipped_folders() {
        let mut k = Skipped::default();
        k.add("D:\\Root\\AppData");
        assert!(k.covers("D:\\Root\\AppData\\Local\\x.tmp"));
        assert!(k.covers("d:\\root\\appdata\\y"));
        assert!(!k.covers("D:\\Root\\AppData"), "the folder itself is not covered");
        assert!(!k.covers("D:\\Root\\AppDataX\\y"));
        k.forget("D:\\Root");
        assert!(!k.covers("D:\\Root\\AppData\\Local\\x.tmp"), "forgotten with its parent");
        for i in 0..100 {
            k.add(&format!("D:\\R\\{i}"));
        }
        assert!(k.dirs.len() <= Skipped::MAX);
        assert!(k.covers("D:\\R\\99\\f"));
    }

    #[test]
    fn root_containment() {
        assert!(within("D:\\", "D:\\"));
        assert!(within("D:\\Work\\a.txt", "D:\\"));
        assert!(within("d:\\work\\A.txt", "D:\\Work"));
        assert!(within("D:\\Work", "D:\\Work\\"));
        assert!(!within("D:\\Workshop\\a.txt", "D:\\Work"));
        assert!(!within("C:\\Work\\a.txt", "D:\\Work"));
        assert!(within("C:\\Users\\Şəkil\\x", "C:\\Users\\şəkil"));
        assert!(within("\\\\server\\share\\doc.txt", "\\\\server\\share"));
    }
}

#[cfg(all(test, windows))]
mod protect_tests {
    use super::*;

    #[test]
    fn protected_folders_are_never_scanned() {
        let p = crate::protect::paths();
        assert!(!p.is_empty(), "APPDATA / LOCALAPPDATA / USERPROFILE are set on Windows");
        let s = Settings { index_roots: vec![p[0].clone(), "D:\\Work".into()], ..Settings::default() };
        let cfg = scan_config(&s, Path::new("C:\\SeekData"));
        assert_eq!(cfg.roots, vec!["D:\\Work".to_string()]);
        for dir in &p {
            assert!(cfg.path_excluded(&format!("{dir}\\Default\\Login Data")), "{dir}");
        }
        assert!(cfg.path_excluded("C:\\SeekData\\index.1.seek"));
    }
}

/// What the indexer does when Windows removes a drive, and when it does not.
#[cfg(all(test, windows))]
mod removal_tests {
    use super::*;
    use crate::results::ItemKind;

    struct Dir(PathBuf);

    impl Dir {
        fn new(tag: &str) -> Dir {
            let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
            let p = std::env::temp_dir().join(format!("seek-rm-{tag}-{}-{n}", std::process::id()));
            std::fs::create_dir_all(&p).unwrap();
            Dir(p)
        }

        fn s(&self) -> String {
            self.0.to_string_lossy().to_string()
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            crate::watch::clear_removing_for_test(&self.s());
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn wait(what: &str, mut f: impl FnMut() -> bool) {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(20) {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        panic!("timed out waiting for {what}");
    }

    /// True if a file called exactly `name` is in the index.
    fn has(e: &Engine, name: &str) -> bool {
        e.search_now(name).items.iter().any(|i| matches!(i.kind, ItemKind::File) && i.title == name)
    }

    fn ready(e: &Engine) -> bool {
        let s = e.status();
        s.phase == Phase::Ready && !s.scanning
    }

    /// Nothing holds `dir` open (an exclusive open succeeds).
    fn is_free(dir: &str) -> bool {
        crate::watch::is_free_for_test(dir)
    }

    #[test]
    fn released_drive_is_left_alone_until_removal_fails_or_it_returns() {
        let home = Dir::new("home");
        let drive = Dir::new("drive");
        let data = Dir::new("data");
        std::fs::write(home.0.join("home-note.txt"), b"").unwrap();
        std::fs::write(drive.0.join("usb-photo.txt"), b"").unwrap();
        let s = Settings {
            index_roots: vec![home.s(), drive.s()],
            provider_apps: false,
            provider_settings: false,
            provider_commands: false,
            web_fallback: false,
            history: false,
            ..Settings::default()
        };
        let e = Engine::start(data.0.clone(), s, |_| {});
        wait("first index", || ready(&e) && has(&e, "usb-photo.txt"));
        assert!(!is_free(&drive.s()), "watched");
        std::fs::write(drive.0.join("pre.txt"), b"").unwrap();
        wait("pre watched", || has(&e, "pre.txt"));

        // Windows asks to remove the drive. The first watcher has epoch 1.
        crate::watch::mark_removing_for_test(&drive.s());
        e.send(Cmd::Watch(1, WatchMsg::Released(1)));
        wait("drive reported missing", || e.status().missing_roots.iter().any(|m| segment::names_equal(m, &drive.s())));

        // A re-check (another drive arrived) must not reopen it, and a scan
        // must not read it.
        e.recheck_roots();
        e.rebuild();
        wait("rescan without the drive", || ready(&e) && !has(&e, "usb-photo.txt"));
        assert!(has(&e, "home-note.txt"), "other folders are still indexed");
        assert!(e.status().missing_roots.iter().any(|m| segment::names_equal(m, &drive.s())), "still missing after the scan");

        // The removal fails: the drive is read and watched again.
        crate::watch::clear_removing_for_test(&drive.s());
        e.send(Cmd::Watch(1, WatchMsg::Restored(1)));
        wait("drive indexed again", || ready(&e) && has(&e, "usb-photo.txt"));
        assert!(e.status().missing_roots.is_empty());
        std::fs::write(drive.0.join("later.txt"), b"").unwrap();
        wait("watched", || has(&e, "later.txt"));
        e.shutdown();
    }

    #[test]
    fn a_scan_running_when_the_drive_is_released_is_restarted_without_it() {
        let drive = Dir::new("only-drive");
        let data = Dir::new("data2");
        // Enough folders that the first scan is still running when the
        // message arrives.
        for i in 0..300 {
            let d = drive.0.join(format!("d{i}"));
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("f.txt"), b"").unwrap();
        }
        let s = Settings {
            index_roots: vec![drive.s()],
            provider_apps: false,
            provider_settings: false,
            provider_commands: false,
            web_fallback: false,
            history: false,
            ..Settings::default()
        };
        let e = Engine::start(data.0.clone(), s, |_| {});
        wait("scan started", || e.status().scanning || ready(&e));
        crate::watch::mark_removing_for_test(&drive.s());
        e.send(Cmd::Watch(1, WatchMsg::Released(0)));
        // The only root is being removed: no scan may be left running, and
        // the engine stays responsive.
        wait("scan stopped", || !e.status().scanning);
        wait("reported missing", || !e.status().missing_roots.is_empty());
        crate::watch::clear_removing_for_test(&drive.s());
        e.send(Cmd::Watch(1, WatchMsg::Restored(0)));
        wait("indexed after restore", || ready(&e) && e.status().entries >= 600);
        e.shutdown();
    }
}
