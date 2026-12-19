//! End-to-end tests of the engine on real temporary folders: initial index,
//! live updates through the change watcher, persistence across restarts and
//! recovery from a corrupted index file.
#![cfg(windows)]

use seek_core::engine::{Engine, Phase};
use seek_core::results::ItemKind;
use seek_core::settings::Settings;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let p = std::env::temp_dir().join(format!("seek-it-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&p).unwrap();
        TempDir(p)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[allow(clippy::field_reassign_with_default)]
fn settings_for(root: &Path) -> Settings {
    let mut s = Settings::default();
    s.index_roots = vec![root.to_string_lossy().to_string()];
    s.provider_apps = false;
    s.provider_settings = false;
    s.provider_commands = false;
    s.web_fallback = false;
    s.history = false;
    s
}

fn wait_until(what: &str, mut f: impl FnMut() -> bool) {
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(20) {
        if f() {
            return;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    panic!("timed out waiting for {what}");
}

fn titles(e: &Engine, q: &str) -> Vec<String> {
    e.search_now(q).items.into_iter().filter(|i| matches!(i.kind, ItemKind::File | ItemKind::Folder)).map(|i| i.title).collect()
}

fn ready(e: &Engine) -> bool {
    let s = e.status();
    s.phase == Phase::Ready && !s.scanning
}

#[test]
fn index_watch_restart_recover() {
    let root = TempDir::new("root");
    let data = TempDir::new("data");
    let r = &root.0;
    std::fs::create_dir_all(r.join("Projects\\Seek\\src")).unwrap();
    std::fs::create_dir_all(r.join("node_modules\\lib")).unwrap();
    std::fs::write(r.join("Projects\\Annual Report 2025.pdf"), b"x").unwrap();
    std::fs::write(r.join("Projects\\Seek\\src\\main.rs"), b"fn main() {}").unwrap();
    std::fs::write(r.join("node_modules\\lib\\report.js"), b"").unwrap();
    std::fs::write(r.join("Şəkil.png"), b"img").unwrap();

    let e = Engine::start(data.0.clone(), settings_for(r), |_| {});
    wait_until("initial index", || ready(&e));
    assert_eq!(titles(&e, "annual report"), vec!["Annual Report 2025.pdf"]);
    assert!(titles(&e, "report.js").is_empty(), "excluded folder must not be indexed");
    assert_eq!(titles(&e, "sekil"), vec!["Şəkil.png"]);
    assert_eq!(titles(&e, "main ext:rs"), vec!["main.rs"]);
    assert!(titles(&e, "type:folder seek").contains(&"Seek".to_string()));

    // Live updates.
    std::fs::write(r.join("Projects\\Budget plan.xlsx"), b"1").unwrap();
    wait_until("created file", || titles(&e, "budget plan") == ["Budget plan.xlsx"]);
    std::fs::rename(r.join("Projects\\Budget plan.xlsx"), r.join("Projects\\Seek\\Forecast.xlsx")).unwrap();
    wait_until("renamed file", || titles(&e, "forecast") == ["Forecast.xlsx"] && titles(&e, "budget plan").is_empty());
    let hit = e.search_now("forecast").items.into_iter().find(|i| i.kind == ItemKind::File).unwrap();
    assert!(hit.key.ends_with("Projects\\Seek\\Forecast.xlsx"), "{}", hit.key);
    std::fs::remove_file(r.join("Projects\\Seek\\Forecast.xlsx")).unwrap();
    wait_until("deleted file", || titles(&e, "forecast").is_empty());

    // A new folder with content moved in from outside the indexed root.
    let outside = TempDir::new("outside");
    std::fs::create_dir_all(outside.0.join("Imported\\deep")).unwrap();
    std::fs::write(outside.0.join("Imported\\deep\\needle.txt"), b"").unwrap();
    if std::fs::rename(outside.0.join("Imported"), r.join("Imported")).is_ok() {
        wait_until("moved-in folder", || titles(&e, "needle") == ["needle.txt"]);
    }
    // Directory rename keeps descendants addressable under the new path.
    std::fs::rename(r.join("Projects\\Seek"), r.join("Projects\\Finder")).unwrap();
    wait_until("renamed folder", || e.search_now("main.rs").items.iter().any(|i| i.key.ends_with("Projects\\Finder\\src\\main.rs")));

    e.shutdown();
    drop(e);

    // Restart: the stored index is served immediately (no scan needed).
    let mut s2 = settings_for(r);
    s2.rescan_on_startup = false;
    let e = Engine::start(data.0.clone(), s2.clone(), |_| {});
    wait_until("reload", || ready(&e));
    assert!(titles(&e, "needle").len() <= 1);
    assert!(e.search_now("main.rs").items.iter().any(|i| i.key.ends_with("Projects\\Finder\\src\\main.rs")));
    e.shutdown();
    drop(e);

    // Corrupt every stored index: the engine discards it and rebuilds.
    for f in std::fs::read_dir(&data.0).unwrap().flatten() {
        let name = f.file_name().to_string_lossy().to_string();
        if name.starts_with("index.") && name.ends_with(".seek") {
            let mut b = std::fs::read(f.path()).unwrap();
            let n = b.len();
            b[n / 2] ^= 0x5A;
            std::fs::write(f.path(), b).unwrap();
        }
    }
    let e = Engine::start(data.0.clone(), s2, |_| {});
    wait_until("rebuild after corruption", || ready(&e) && titles(&e, "annual") == ["Annual Report 2025.pdf"]);
}

#[test]
fn calculator_web_and_errors() {
    let root = TempDir::new("calc");
    let data = TempDir::new("calcdata");
    let mut s = settings_for(&root.0);
    s.web_fallback = true;
    s.provider_commands = true;
    s.provider_settings = true;
    let e = Engine::start(data.0.clone(), s, |_| {});
    let r = e.search_now("2+3*4");
    assert_eq!(r.items[0].kind, ItemKind::Calc);
    assert_eq!(r.items[0].title, "= 14");
    let r = e.search_now("10 km to mi");
    assert_eq!(r.items[0].kind, ItemKind::Calc);
    assert!(r.items[0].title.starts_with("6.2137"), "{}", r.items[0].title);
    // Every word of a multi-word query may match anywhere in a name.
    let r = e.search_now("rebuild index");
    assert_eq!(r.items[0].title, "Rebuild file index");
    assert_eq!(r.items[0].kind, ItemKind::Command);
    let r = e.search_now("default apps");
    assert_eq!(r.items[0].title, "Default apps");
    // A web search is only ever offered, never performed: it is a result row.
    let r = e.search_now("google: rust lang");
    assert_eq!(r.items.len(), 1);
    assert_eq!(r.items[0].kind, ItemKind::Web);
    assert!(r.items[0].subtitle.starts_with("https://www.google.com/search?q=rust+lang"));
    let r = e.search_now("size:>banana");
    assert_eq!(r.items[0].kind, ItemKind::Info);
    // Identifier-like text is not treated as arithmetic.
    let r = e.search_now("2024-01-05");
    assert!(r.items.iter().all(|i| i.kind != ItemKind::Calc));
    // Fallback web row comes last.
    let r = e.search_now("zzqx unlikely");
    assert_eq!(r.items.last().map(|i| i.kind), Some(ItemKind::Web));
}

#[test]
fn history_and_pins() {
    let root = TempDir::new("hist");
    let data = TempDir::new("histdata");
    std::fs::write(root.0.join("notes.txt"), b"").unwrap();
    std::fs::write(root.0.join("notebook.txt"), b"").unwrap();
    let mut s = settings_for(&root.0);
    s.history = true;
    let e = Engine::start(data.0.clone(), s.clone(), |_| {});
    wait_until("index", || ready(&e));
    let r = e.search_now("note");
    let book = r.items.iter().find(|i| i.title == "notebook.txt").unwrap().clone();
    assert_eq!(r.items[0].title, "notes.txt", "shorter name wins with no history");
    for _ in 0..3 {
        e.record_open(&book, "note");
    }
    let r = e.search_now("note");
    assert_eq!(r.items[0].title, "notebook.txt", "learned choice for this query");
    // Empty query shows recent items; pins come first.
    let notes = r.items.iter().find(|i| i.title == "notes.txt").unwrap().clone();
    e.pin(&notes);
    let r = e.search_now("");
    assert_eq!(r.items[0].title, "notes.txt");
    assert!(r.items[0].pinned);
    assert_eq!(r.items[1].title, "notebook.txt");
    e.shutdown();
    drop(e);
    // Persisted.
    let e = Engine::start(data.0.clone(), s, |_| {});
    wait_until("index", || ready(&e));
    let r = e.search_now("");
    assert_eq!(r.items.len(), 2);
    e.clear_history();
    let r = e.search_now("");
    assert_eq!(r.items.len(), 1, "pins survive clearing history");
    e.forget(&notes.key);
    e.unpin(&notes.key);
    assert!(e.search_now("").items.is_empty());
    e.shutdown();
}

#[test]
fn content_search_is_opt_in_and_bounded() {
    let root = TempDir::new("content");
    let data = TempDir::new("contentdata");
    let r = &root.0;
    std::fs::create_dir_all(r.join("docs")).unwrap();
    std::fs::write(r.join("docs\\plan.md"), "Quarterly BUDGET review").unwrap();
    std::fs::write(r.join("docs\\notes.txt"), "nothing relevant").unwrap();
    std::fs::write(r.join("docs\\budget-named.txt"), "unrelated text").unwrap();
    std::fs::write(r.join("docs\\binary.txt"), b"budget\0\0\0binary").unwrap();
    std::fs::write(r.join("docs\\image.png"), "budget inside a png is not read").unwrap();
    let mut s = settings_for(r);
    let e = Engine::start(data.0.clone(), s.clone(), |_| {});
    wait_until("index", || ready(&e));
    // Off by default: a notice, no file reads.
    let res = e.search_now("content:budget");
    assert!(res.items.iter().all(|i| i.kind == ItemKind::Info || i.kind == ItemKind::Web));
    s.content_search = true;
    e.set_settings(s.clone());
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(titles(&e, "content:budget"), vec!["plan.md".to_string()]);
    // Combined with filters.
    assert_eq!(titles(&e, "content:budget ext:txt"), Vec::<String>::new());
    assert_eq!(titles(&e, "content:relevant ext:txt"), vec!["notes.txt".to_string()]);
    // Size limit: files larger than the limit are skipped.
    s.content_max_kb = 16;
    std::fs::write(r.join("docs\\big.log"), format!("{}budget", "x".repeat(20 * 1024))).unwrap();
    e.set_settings(s);
    wait_until("big.log indexed", || !titles(&e, "big.log").is_empty());
    assert_eq!(titles(&e, "content:budget"), vec!["plan.md".to_string()]);
    e.shutdown();
}

/// A folder excluded (or removed) in settings disappears from results at
/// once, even while the index still holds it: here indexing is paused, so
/// no rescan replaces the index.
#[test]
fn new_exclusions_apply_before_the_rescan() {
    let root = TempDir::new("excl");
    let other = TempDir::new("excl-other");
    let data = TempDir::new("excldata");
    std::fs::create_dir_all(root.0.join("Private\\deep")).unwrap();
    std::fs::write(root.0.join("Private\\deep\\salary.xlsx"), b"").unwrap();
    std::fs::write(root.0.join("public.txt"), b"").unwrap();
    std::fs::write(other.0.join("elsewhere.txt"), b"").unwrap();
    let mut s = settings_for(&root.0);
    s.index_roots.push(other.0.to_string_lossy().to_string());
    let e = Engine::start(data.0.clone(), s.clone(), |_| {});
    wait_until("index", || ready(&e));
    assert_eq!(titles(&e, "salary"), ["salary.xlsx"]);
    assert_eq!(titles(&e, "elsewhere"), ["elsewhere.txt"]);

    s.index_paused = true;
    e.set_settings(s.clone());
    wait_until("paused", || e.status().phase == Phase::Paused);
    s.exclude_paths.push(root.0.join("Private").to_string_lossy().to_string());
    s.index_roots.truncate(1);
    e.set_settings(s.clone());
    assert!(titles(&e, "salary").is_empty(), "excluded folder content is hidden at once");
    assert!(titles(&e, "type:folder private").is_empty(), "the excluded folder itself too");
    assert!(titles(&e, "elsewhere").is_empty(), "removed folder is hidden at once");
    assert_eq!(titles(&e, "public"), ["public.txt"]);

    // Lifting the exclusion shows the folder again, from the same index.
    s.exclude_paths.clear();
    e.set_settings(s.clone());
    assert_eq!(titles(&e, "salary"), ["salary.xlsx"], "exclusion lifted");
    e.shutdown();
}

/// Changes held in memory are saved at exit under the settings they were
/// indexed with. Saving them as if they matched new settings made an
/// excluded folder come back after a restart.
#[test]
fn exit_after_settings_change_does_not_keep_excluded_items() {
    let root = TempDir::new("compact");
    let data = TempDir::new("compactdata");
    std::fs::create_dir_all(root.0.join("Private")).unwrap();
    std::fs::write(root.0.join("Private\\salary.xlsx"), b"").unwrap();
    let mut s = settings_for(&root.0);
    s.rescan_on_startup = false;
    let e = Engine::start(data.0.clone(), s.clone(), |_| {});
    wait_until("index", || ready(&e));
    // A live change, so there is something to save at exit.
    std::fs::write(root.0.join("Private\\bonus.xlsx"), b"").unwrap();
    wait_until("live change", || titles(&e, "bonus") == ["bonus.xlsx"]);
    s.index_paused = true;
    e.set_settings(s.clone());
    wait_until("paused", || e.status().phase == Phase::Paused);
    s.exclude_paths.push(root.0.join("Private").to_string_lossy().to_string());
    e.set_settings(s.clone());
    e.shutdown();
    drop(e);

    s.index_paused = false;
    let e = Engine::start(data.0.clone(), s, |_| {});
    wait_until("index", || ready(&e));
    assert!(titles(&e, "salary").is_empty(), "excluded before exit, still excluded after");
    assert!(titles(&e, "bonus").is_empty());
    e.shutdown();
}

/// Cloud placeholders and offline files are never read by content search
/// (reading one would download it). Synthetic files marked offline stand in
/// for them.
#[test]
fn content_search_skips_offline_files() {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_OFFLINE, SetFileAttributesW};
    let mark_offline = |p: &Path| {
        let w: Vec<u16> = p.as_os_str().encode_wide().chain(Some(0)).collect();
        // SAFETY: NUL-terminated path of a file this test created.
        assert_ne!(unsafe { SetFileAttributesW(w.as_ptr(), FILE_ATTRIBUTE_OFFLINE) }, 0);
    };
    let root = TempDir::new("offline");
    let data = TempDir::new("offlinedata");
    std::fs::write(root.0.join("local.md"), "budget").unwrap();
    std::fs::write(root.0.join("cloud.md"), "budget").unwrap();
    std::fs::write(root.0.join("later.md"), "budget").unwrap();
    mark_offline(&root.0.join("cloud.md"));
    let mut s = settings_for(&root.0);
    s.content_search = true;
    let e = Engine::start(data.0.clone(), s, |_| {});
    wait_until("index", || ready(&e));
    assert_eq!(titles(&e, "content:budget").len(), 2);
    // Marked offline after indexing: caught when the file is about to be read.
    mark_offline(&root.0.join("later.md"));
    assert_eq!(titles(&e, "content:budget"), ["local.md"]);
    assert_eq!(titles(&e, "cloud.md"), ["cloud.md"], "still found by name");
    e.shutdown();
}

/// A folder that was missing (a drive not connected) is indexed and watched
/// once it is back and Seek is told a volume arrived.
#[test]
fn missing_folder_is_indexed_when_it_returns() {
    let root = TempDir::new("present");
    let data = TempDir::new("returndata");
    let gone = root.0.with_file_name(format!("{}-drive", root.0.file_name().unwrap().to_string_lossy()));
    let _cleanup = TempDir(gone.clone());
    let _ = std::fs::remove_dir_all(&gone);
    std::fs::write(root.0.join("here.txt"), b"").unwrap();
    let mut s = settings_for(&root.0);
    s.index_roots.push(gone.to_string_lossy().to_string());
    let e = Engine::start(data.0.clone(), s, |_| {});
    wait_until("index", || ready(&e) && !e.status().missing_roots.is_empty());
    e.recheck_roots();
    std::thread::sleep(Duration::from_millis(100));
    assert!(e.status().missing_roots.len() == 1, "still missing: nothing to do");

    std::fs::create_dir_all(gone.join("Photos")).unwrap();
    std::fs::write(gone.join("Photos\\trip.jpg"), b"").unwrap();
    e.recheck_roots();
    wait_until("returned folder indexed", || titles(&e, "trip") == ["trip.jpg"]);
    assert!(e.status().missing_roots.is_empty());
    // And watched again.
    std::fs::write(gone.join("new.txt"), b"").unwrap();
    wait_until("watched", || titles(&e, "new.txt").first().is_some_and(|t| t == "new.txt"));
    e.shutdown();
}
