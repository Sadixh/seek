//! Ranking relevance suite: for typical queries over a realistic tree, the
//! expected item must be ranked first (or within the stated position).
//! Ranking is deterministic, so these are exact assertions.

use seek_core::fold::fold;
use seek_core::index::search::{Plan, Source, search};
use seek_core::index::segment::Segment;
use seek_core::index::state::IndexState;
use seek_core::index::{F_DIR, F_HIDDEN, F_ROOT, MemTable, Meta};
use seek_core::query::{self, ParseContext};
use std::collections::HashMap;
use std::sync::Arc;

const NOW: i64 = 1_765_000_000; // fixed clock for date filters

/// Paths ending in `\` are folders. Optional `|size|age_days|h` suffix.
const CORPUS: &[&str] = &[
    "C:\\Users\\sam\\Documents\\",
    "C:\\Users\\sam\\Documents\\Annual Report 2025.pdf|2400000|30",
    "C:\\Users\\sam\\Documents\\annual-report-draft.docx|80000|200",
    "C:\\Users\\sam\\Documents\\Reports\\",
    "C:\\Users\\sam\\Documents\\Reports\\q3 sales report.xlsx|50000|10",
    "C:\\Users\\sam\\Documents\\Reports\\report.txt|100|2",
    "C:\\Users\\sam\\Documents\\Taxes\\",
    "C:\\Users\\sam\\Documents\\Taxes\\2024 tax return.pdf|900000|300",
    "C:\\Users\\sam\\Documents\\Resume - Sam.docx|40000|100",
    "C:\\Users\\sam\\Documents\\Şəkillər\\",
    "C:\\Users\\sam\\Documents\\Şəkillər\\Bakı gecə.jpg|3000000|50",
    "C:\\Users\\sam\\Documents\\Документы\\",
    "C:\\Users\\sam\\Documents\\Документы\\Отчёт.docx|30000|5",
    "C:\\Users\\sam\\Pictures\\",
    "C:\\Users\\sam\\Pictures\\Vacation 2024\\",
    "C:\\Users\\sam\\Pictures\\Vacation 2024\\IMG_0001.JPG|4000000|400",
    "C:\\Users\\sam\\Pictures\\Vacation 2024\\IMG_0002.JPG|4100000|400",
    "C:\\Users\\sam\\Pictures\\Vacation 2024\\IMG_0010.JPG|3900000|400",
    "C:\\Users\\sam\\Pictures\\Screenshots\\",
    "C:\\Users\\sam\\Pictures\\Screenshots\\Screenshot 2025-03-01 101112.png|300000|60",
    "C:\\Users\\sam\\Downloads\\",
    "C:\\Users\\sam\\Downloads\\VSCodeUserSetup-x64.exe|95000000|20",
    "C:\\Users\\sam\\Downloads\\setup.exe|1000000|700",
    "C:\\Users\\sam\\Downloads\\invoice_march.pdf|120000|90",
    "C:\\Users\\sam\\Downloads\\invoice_april.pdf|125000|60",
    "C:\\Users\\sam\\Music\\",
    "C:\\Users\\sam\\Music\\Moonlight Sonata.mp3|9000000|1000",
    "C:\\Users\\sam\\source\\",
    "C:\\Users\\sam\\source\\seek\\",
    "C:\\Users\\sam\\source\\seek\\Cargo.toml|900|1",
    "C:\\Users\\sam\\source\\seek\\README.md|8000|1",
    "C:\\Users\\sam\\source\\seek\\src\\",
    "C:\\Users\\sam\\source\\seek\\src\\main.rs|5000|1",
    "C:\\Users\\sam\\source\\seek\\src\\search_engine.rs|25000|1",
    "C:\\Users\\sam\\source\\seek\\src\\SearchEngine.cs|25000|1",
    "C:\\Users\\sam\\source\\seek\\target\\",
    "C:\\Users\\sam\\source\\seek\\target\\debug\\",
    "C:\\Users\\sam\\source\\seek\\target\\debug\\seek.exe|4000000|1",
    "C:\\Users\\sam\\source\\other\\",
    "C:\\Users\\sam\\source\\other\\deep\\deeper\\deepest\\",
    "C:\\Users\\sam\\source\\other\\deep\\deeper\\deepest\\report.txt|100|2",
    "C:\\Users\\sam\\source\\other\\notes.md|300|3",
    "C:\\Users\\sam\\Desktop\\",
    "C:\\Users\\sam\\Desktop\\Budget.xlsx|60000|4",
    "C:\\Users\\sam\\Desktop\\budget-old.xlsx|60000|900",
    "C:\\Users\\sam\\Desktop\\desktop.ini|200|900|h",
    "C:\\Users\\sam\\Desktop\\Photoshop.lnk|2000|100",
];

fn build() -> (MemTable, HashMap<String, u32>) {
    let mut mt = MemTable::new();
    let mut ids: HashMap<String, u32> = HashMap::new();
    let root = mt.push(u32::MAX, "C:\\", "c:\\", Meta { size: 0, mtime: 0, flags: F_DIR | F_ROOT }).unwrap();
    ids.insert("C:\\".into(), root);
    for line in CORPUS {
        let mut parts = line.split('|');
        let path = parts.next().unwrap();
        let size: u64 = parts.next().map_or(0, |s| s.parse().unwrap());
        let age: i64 = parts.next().map_or(0, |s| s.parse().unwrap());
        let hidden = parts.next() == Some("h");
        let is_dir = path.ends_with('\\');
        let trimmed = path.trim_end_matches('\\');
        let mut parent = root;
        let mut cur = String::from("C:");
        let comps: Vec<&str> = trimmed[3..].split('\\').collect();
        for (i, c) in comps.iter().enumerate() {
            cur.push('\\');
            cur.push_str(c);
            let last = i + 1 == comps.len();
            if let Some(&id) = ids.get(&cur) {
                parent = id;
                continue;
            }
            let dir = !last || is_dir;
            let mut flags = if dir { F_DIR } else { 0 };
            if last && hidden {
                flags |= F_HIDDEN;
            }
            let meta = Meta { size: if dir { 0 } else { size }, mtime: NOW - age * 86_400, flags };
            let id = mt.push(parent, c, &fold(c), meta).unwrap();
            ids.insert(cur.clone(), id);
            parent = id;
        }
    }
    (mt, ids)
}

struct Fixture {
    state: IndexState,
}

impl Fixture {
    fn new() -> Fixture {
        let (mt, _) = build();
        let seg = Segment::from_memtable(&mt, 1).unwrap();
        Fixture { state: IndexState::new(Arc::new(seg)) }
    }

    fn query(&self, text: &str, threads: usize) -> Vec<String> {
        let q = query::parse(text, &ParseContext { now: NOW, tz_offset: 0 });
        assert!(q.errors.is_empty(), "{text}: {:?}", q.errors);
        let scope: Vec<u32> = q.in_dirs.iter().filter_map(|d| self.state.lookup(d)).collect();
        let plan = Plan {
            terms: &q.terms,
            excludes: &q.excludes,
            exts: &q.exts,
            kind: q.kind,
            path_terms: &q.path_terms,
            scope,
            size: q.size,
            date: q.date,
            show_hidden: false,
            fuzzy: true,
            limit: 20,
            now: NOW,
        };
        let found = search(Source::State(&self.state), &plan, threads, &|| false);
        found.hits.iter().map(|h| self.state.path(h.id)).collect()
    }

    fn names(&self, text: &str) -> Vec<String> {
        self.query(text, 1).iter().map(|p| p.rsplit('\\').next().unwrap().to_string()).collect()
    }
}

fn top(f: &Fixture, q: &str, expect: &str) {
    let n = f.names(q);
    assert_eq!(n.first().map(String::as_str), Some(expect), "query {q:?} → {n:?}");
}

fn within(f: &Fixture, q: &str, expect: &str, k: usize) {
    let n = f.names(q);
    let pos = n.iter().position(|x| x == expect);
    assert!(pos.is_some_and(|p| p < k), "query {q:?}: {expect} not in top {k}: {n:?}");
}

fn absent(f: &Fixture, q: &str, name: &str) {
    let n = f.names(q);
    assert!(!n.iter().any(|x| x == name), "query {q:?} should not include {name}: {n:?}");
}

#[test]
fn exact_and_prefix() {
    let f = Fixture::new();
    top(&f, "report.txt", "report.txt");
    top(&f, "cargo.toml", "Cargo.toml");
    top(&f, "budget", "Budget.xlsx");
    top(&f, "readme", "README.md");
    top(&f, "main", "main.rs");
    top(&f, "taxes", "Taxes");
    // Shallower of two equal names wins.
    let r = f.query("report.txt", 1);
    assert!(r[0].ends_with("Documents\\Reports\\report.txt"), "{r:?}");
}

#[test]
fn word_prefix_and_acronyms() {
    let f = Fixture::new();
    top(&f, "sonata", "Moonlight Sonata.mp3");
    within(&f, "sales", "q3 sales report.xlsx", 1);
    top(&f, "vscode", "VSCodeUserSetup-x64.exe");
    within(&f, "se", "search_engine.rs", 6);
    top(&f, "searcheng", "SearchEngine.cs");
    within(&f, "seng", "search_engine.rs", 2);
    within(&f, "seng", "SearchEngine.cs", 2);
}

#[test]
fn multi_term() {
    let f = Fixture::new();
    top(&f, "annual report", "Annual Report 2025.pdf");
    within(&f, "report annual", "Annual Report 2025.pdf", 2);
    top(&f, "invoice april", "invoice_april.pdf");
    // Terms may match the path as long as one matches the name.
    top(&f, "vacation 0002", "IMG_0002.JPG");
    top(&f, "taxes return", "2024 tax return.pdf");
    // Quoted exact phrase.
    top(&f, "\"tax return\"", "2024 tax return.pdf");
    absent(&f, "\"annual report draft\"", "Annual Report 2025.pdf");
}

#[test]
fn unicode_folding() {
    let f = Fixture::new();
    top(&f, "sekiller", "Şəkillər");
    top(&f, "baki", "Bakı gecə.jpg");
    top(&f, "Bakı", "Bakı gecə.jpg");
    top(&f, "отчет", "Отчёт.docx");
    top(&f, "ОТЧЁТ", "Отчёт.docx");
    top(&f, "документы", "Документы");
}

#[test]
fn typos() {
    let f = Fixture::new();
    top(&f, "budegt", "Budget.xlsx");
    top(&f, "sonatta", "Moonlight Sonata.mp3");
    within(&f, "invoce", "invoice_march.pdf", 2);
    // Very short queries never typo-match.
    absent(&f, "zx", "Budget.xlsx");
}

#[test]
fn filters() {
    let f = Fixture::new();
    assert_eq!(f.names("ext:pdf invoice"), vec!["invoice_april.pdf", "invoice_march.pdf"]);
    assert!(f.names("*.jpg").iter().all(|n| n.to_lowercase().ends_with(".jpg")));
    assert_eq!(f.names("type:image img").len(), 3);
    assert!(f.names("type:folder report").iter().all(|n| n == "Reports"));
    assert_eq!(f.names("report path:deepest"), vec!["report.txt"]);
    assert!(f.query("report path:deepest", 1)[0].contains("deepest"));
    assert_eq!(f.names("size:>50mb"), vec!["VSCodeUserSetup-x64.exe"]);
    let recent = f.names("date:week ext:rs");
    assert_eq!(recent.len(), 2, "{recent:?}");
    assert!(f.names("budget date:<2y").contains(&"Budget.xlsx".to_string()));
    assert!(!f.names("budget date:<30d").contains(&"budget-old.xlsx".to_string()));
    assert_eq!(f.names("budget !old"), vec!["Budget.xlsx"]);
    let scoped = f.query("report in:C:\\Users\\sam\\source", 1);
    assert_eq!(scoped.len(), 1);
    assert!(scoped[0].starts_with("C:\\Users\\sam\\source\\"));
    // Natural order for equal-score names.
    assert_eq!(f.names("img_00"), vec!["IMG_0001.JPG", "IMG_0002.JPG", "IMG_0010.JPG"]);
}

#[test]
fn hidden_items_are_filtered() {
    let f = Fixture::new();
    absent(&f, "desktop.ini", "desktop.ini");
}

#[test]
fn deterministic_across_threads_and_runs() {
    let f = Fixture::new();
    for q in ["report", "e", "img", "budget", "s e", "ext:pdf", "type:folder", "x"] {
        let a = f.query(q, 1);
        let b = f.query(q, 4);
        let c = f.query(q, 1);
        assert_eq!(a, b, "{q}");
        assert_eq!(a, c, "{q}");
    }
}

#[test]
fn large_tree_parallel_matches_sequential() {
    // 200K entries so the parallel scan path is used.
    let mut mt = MemTable::new();
    let root = mt.push(u32::MAX, "D:\\", "d:\\", Meta { size: 0, mtime: 0, flags: F_DIR | F_ROOT }).unwrap();
    let words = ["alpha", "bravo", "charlie", "delta", "echo", "foxtrot", "golf", "hotel", "india", "juliet"];
    let mut dirs = vec![root];
    for i in 0..2000u32 {
        let name = format!("{} {} {i}", words[i as usize % 10], words[(i / 10) as usize % 10]);
        let d = mt.push(root, &name, &fold(&name), Meta { size: 0, mtime: 0, flags: F_DIR }).unwrap();
        dirs.push(d);
    }
    let mut x: u64 = 0x9E37_79B9_7F4A_7C15;
    for i in 0..198_000u32 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let p = dirs[(x % dirs.len() as u64) as usize];
        let name = format!("{}_{}_{i}.{}", words[(x >> 8) as usize % 10], words[(x >> 16) as usize % 10], ["txt", "pdf", "rs", "jpg"][(x >> 24) as usize % 4]);
        mt.push(p, &name, &fold(&name), Meta { size: x % 10_000_000, mtime: NOW - (x % 1000) as i64 * 86_400, flags: 0 }).unwrap();
    }
    let seg = Segment::from_memtable(&mt, 1).unwrap();
    let f = Fixture { state: IndexState::new(Arc::new(seg)) };
    for q in ["echo", "golf hotel", "ech", "ext:pdf delta", "juliet_alpha_1", "charlie 7", "hotle", "a"] {
        let a = f.query(q, 1);
        let b = f.query(q, 4);
        assert_eq!(a, b, "{q}");
        assert!(!a.is_empty(), "{q}");
    }
}
