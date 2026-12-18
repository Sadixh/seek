//! Seek benchmark tool.
//!
//! ```text
//! seek-bench synth <entries> [--threads N] [--iters N]
//! seek-bench scan <folder>... [--threads N] [--iters N]
//! ```
//!
//! `synth` builds a deterministic synthetic tree; `scan` indexes real
//! folders with the same scanner the app uses. Both then write and reload
//! the index segment and time a fixed set of representative queries,
//! reporting p50 / p95 / p99 / max over `iters` runs (after one warm-up).
//! Results are printed as Markdown.

use seek_core::fold::fold;
use seek_core::index::search::{Plan, Source, search};
use seek_core::index::segment::{self, Segment};
use seek_core::index::state::IndexState;
use seek_core::index::{F_DIR, F_ROOT, MemTable, Meta};
use seek_core::query::{self, ParseContext};
use std::sync::Arc;
use std::time::{Duration, Instant};

const WORDS: &[&str] = &[
    "report",
    "invoice",
    "budget",
    "photo",
    "image",
    "screenshot",
    "project",
    "notes",
    "draft",
    "final",
    "backup",
    "data",
    "config",
    "settings",
    "readme",
    "license",
    "main",
    "index",
    "test",
    "build",
    "release",
    "debug",
    "assets",
    "icons",
    "music",
    "video",
    "movie",
    "song",
    "album",
    "family",
    "vacation",
    "holiday",
    "travel",
    "summer",
    "winter",
    "spring",
    "autumn",
    "meeting",
    "minutes",
    "contract",
    "letter",
    "resume",
    "cover",
    "presentation",
    "slides",
    "lecture",
    "homework",
    "thesis",
    "paper",
    "article",
    "book",
    "chapter",
    "manual",
    "guide",
    "tutorial",
    "example",
    "sample",
    "template",
    "design",
    "logo",
    "brand",
    "client",
    "customer",
    "order",
    "receipt",
    "statement",
    "tax",
    "salary",
    "payroll",
    "schedule",
    "calendar",
    "plan",
    "roadmap",
    "strategy",
    "analysis",
    "results",
    "summary",
    "overview",
    "proposal",
    "quote",
    "estimate",
    "archive",
    "old",
    "new",
    "temp",
    "cache",
    "log",
    "error",
    "output",
    "input",
    "source",
    "src",
    "lib",
    "bin",
    "docs",
    "tools",
    "scripts",
    "utils",
    "helpers",
    "components",
    "models",
    "views",
    "controllers",
    "services",
    "api",
    "server",
    "client",
    "mobile",
    "desktop",
    "web",
    "app",
    "game",
    "level",
    "map",
    "texture",
    "sound",
    "font",
    "theme",
    "şəkil",
    "sənəd",
    "hesabat",
    "fotoğraf",
    "belge",
    "отчёт",
    "документ",
    "фото",
    "проект",
    "Ünvan",
];
const EXTS: &[(&str, u32)] = &[
    ("txt", 6),
    ("pdf", 6),
    ("docx", 5),
    ("xlsx", 4),
    ("pptx", 2),
    ("jpg", 10),
    ("png", 8),
    ("gif", 1),
    ("mp3", 3),
    ("mp4", 2),
    ("mkv", 1),
    ("zip", 2),
    ("exe", 2),
    ("dll", 6),
    ("js", 8),
    ("ts", 5),
    ("rs", 3),
    ("py", 4),
    ("cs", 3),
    ("cpp", 3),
    ("h", 4),
    ("json", 6),
    ("xml", 3),
    ("html", 3),
    ("css", 3),
    ("md", 3),
    ("log", 3),
    ("ini", 1),
    ("lnk", 1),
    ("dat", 2),
    ("bin", 1),
    ("csv", 2),
];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
}

fn capitalize(w: &str) -> String {
    let mut c = w.chars();
    c.next().map(|f| f.to_uppercase().chain(c).collect()).unwrap_or_default()
}

fn synth(n: usize) -> MemTable {
    let mut mt = MemTable::new();
    let mut rng = Rng(0x2545_F491_4F6C_DD1D);
    let root = mt.push(u32::MAX, "S:\\", "s:\\", Meta { size: 0, mtime: 0, flags: F_DIR | F_ROOT }).unwrap();
    let total_w: u32 = EXTS.iter().map(|e| e.1).sum();
    let now = 1_765_000_000i64;
    let mut dirs: Vec<(u32, u32)> = vec![(root, 0)]; // (id, depth)
    while mt.len() < n {
        // About one folder per 12 files; deeper folders are rarer.
        let (parent, depth) = dirs[rng.below(dirs.len() as u64) as usize];
        let make_dir = rng.below(12) == 0 && depth < 12;
        let w1 = WORDS[rng.below(WORDS.len() as u64) as usize];
        let name = if make_dir {
            match rng.below(4) {
                0 => w1.to_string(),
                1 => format!("{w1} {}", 2000 + rng.below(26)),
                2 => capitalize(w1),
                _ => format!("{w1}_{}", WORDS[rng.below(WORDS.len() as u64) as usize]),
            }
        } else {
            let mut pick = rng.below(total_w as u64) as u32;
            let mut ext = "txt";
            for (e, w) in EXTS {
                if pick < *w {
                    ext = e;
                    break;
                }
                pick -= w;
            }
            let w2 = WORDS[rng.below(WORDS.len() as u64) as usize];
            match rng.below(6) {
                0 => format!("{w1}.{ext}"),
                1 => format!("{w1}-{w2}.{ext}"),
                2 => format!("{w1}_{w2}_{}.{ext}", rng.below(1000)),
                3 => format!("IMG_{:04}.{ext}", rng.below(10_000)),
                4 => format!("{}{}.{ext}", capitalize(w1), capitalize(w2)),
                _ => format!("{w1} {w2} ({}).{ext}", rng.below(20)),
            }
        };
        let meta = Meta {
            size: if make_dir { 0 } else { rng.below(50_000_000) },
            mtime: now - rng.below(3 * 365 * 86_400) as i64,
            flags: if make_dir { F_DIR } else { 0 },
        };
        let Some(id) = mt.push(parent, &name, &fold(&name), meta) else { break };
        if make_dir {
            dirs.push((id, depth + 1));
        }
    }
    mt
}

const QUERIES: &[&str] = &[
    "r",
    "re",
    "rep",
    "report",
    "invoice 2024",
    "budget final",
    "img_00",
    "ext:pdf report",
    "type:image vacation",
    "*.dll",
    "notes path:project",
    "sekil",
    "отчет",
    "reprot",
    "screensht",
    "size:>40mb",
    "date:30d",
    "summary ext:docx",
    "\"final report\"",
    "zzzzqx",
];

fn pct(v: &mut [Duration], p: f64) -> Duration {
    v.sort_unstable();
    let i = ((v.len() as f64 - 1.0) * p).round() as usize;
    v[i.min(v.len() - 1)]
}

fn ms(d: Duration) -> String {
    format!("{:.2}", d.as_secs_f64() * 1000.0)
}

fn run_queries(st: &IndexState, threads: usize, iters: usize) {
    let ctx = ParseContext { now: seek_core::time::now_unix(), tz_offset: 0 };
    println!("\n| Query | Hits | p50 ms | p95 ms | p99 ms | max ms |");
    println!("|---|---:|---:|---:|---:|---:|");
    let mut all = Vec::new();
    for q in QUERIES {
        let pq = query::parse(q, &ctx);
        let plan = Plan {
            terms: &pq.terms,
            excludes: &pq.excludes,
            exts: &pq.exts,
            kind: pq.kind,
            path_terms: &pq.path_terms,
            scope: Vec::new(),
            size: pq.size,
            date: pq.date,
            show_hidden: false,
            fuzzy: true,
            limit: 24,
            now: ctx.now,
        };
        let hits = search(Source::State(st), &plan, threads, &|| false).hits.len();
        let mut times = Vec::with_capacity(iters);
        for _ in 0..iters {
            let t = Instant::now();
            let f = search(Source::State(st), &plan, threads, &|| false);
            times.push(t.elapsed());
            std::hint::black_box(f);
        }
        all.extend_from_slice(&times);
        println!(
            "| `{}` | {hits} | {} | {} | {} | {} |",
            q.replace('|', "\\|"),
            ms(pct(&mut times, 0.50)),
            ms(pct(&mut times, 0.95)),
            ms(pct(&mut times, 0.99)),
            ms(pct(&mut times, 1.0))
        );
    }
    println!(
        "| **all queries** | | **{}** | **{}** | **{}** | **{}** |",
        ms(pct(&mut all, 0.50)),
        ms(pct(&mut all, 0.95)),
        ms(pct(&mut all, 0.99)),
        ms(pct(&mut all, 1.0))
    );
}

fn persist_and_load(mt: &MemTable) -> IndexState {
    let dir = std::env::temp_dir().join(format!("seek-bench-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let path = dir.join("index.1.seek");
    let t = Instant::now();
    let summary = segment::write(mt, Some(&path), 1, 0).expect("write segment");
    let write = t.elapsed();
    let t = Instant::now();
    let seg = Segment::open(&path).expect("open segment");
    let open = t.elapsed();
    let bytes = seg.byte_len();
    println!("| Index file | {:.1} MiB ({:.1} bytes/entry) |", bytes as f64 / 1048576.0, bytes as f64 / summary.entries.max(1) as f64);
    println!("| Write segment | {} ms |", ms(write));
    println!("| Open + validate (CRC, structure) | {} ms |", ms(open));
    let st = IndexState::new(Arc::new(seg));
    // The file stays mapped; delete it at exit (Windows allows delete-on-close
    // semantics through the DELETE share flag).
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_dir(&dir);
    st
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut threads = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(1, 8);
    let mut iters = 50usize;
    let mut pos = Vec::new();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--threads" => {
                threads = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(threads);
                i += 1;
            }
            "--iters" => {
                iters = args.get(i + 1).and_then(|v| v.parse().ok()).unwrap_or(iters).max(1);
                i += 1;
            }
            a => pos.push(a.to_string()),
        }
        i += 1;
    }
    let Some(cmd) = pos.first().cloned() else {
        eprintln!("usage: seek-bench synth <entries> | scan <folder>... [--threads N] [--iters N]");
        std::process::exit(2);
    };
    println!("## seek-bench {}\n", pos.join(" "));
    println!("Search threads: {threads}; iterations per query: {iters} (after 1 warm-up)\n");
    println!("| Metric | Value |\n|---|---|");
    let mt = match cmd.as_str() {
        "synth" => {
            let n: usize = pos.get(1).and_then(|v| v.parse().ok()).unwrap_or(100_000);
            let t = Instant::now();
            let mt = synth(n);
            println!("| Entries | {} |", mt.len());
            println!("| Generate (in memory) | {} ms |", ms(t.elapsed()));
            mt
        }
        #[cfg(windows)]
        "scan" => {
            use seek_core::scan::{Control, Progress, ScanConfig, auto_threads, scan};
            let roots: Vec<String> = pos[1..].to_vec();
            let defaults = seek_core::settings::Settings::default();
            let cfg = ScanConfig {
                threads: auto_threads(&roots),
                roots,
                exclude_paths: Vec::new(),
                exclude_names: defaults.exclude_names.clone(),
                index_hidden: false,
                index_system: false,
                follow_links: false,
                background: false,
            };
            let table = Arc::new(std::sync::Mutex::new(MemTable::new()));
            let t = Instant::now();
            let stats = scan(&cfg, &table, &Progress::default(), &Control::default());
            let el = t.elapsed();
            let mt = Arc::try_unwrap(table).ok().and_then(|m| m.into_inner().ok()).expect("scan table");
            println!("| Scanner threads | {} |", cfg.threads);
            println!("| Entries | {} |", mt.len());
            println!("| Scan time | {} ms ({:.0} entries/s) |", ms(el), mt.len() as f64 / el.as_secs_f64().max(1e-9));
            println!("| Access denied folders | {} |", stats.denied);
            mt
        }
        _ => {
            eprintln!("unknown command {cmd}");
            std::process::exit(2);
        }
    };
    println!("| In-memory table | {:.1} MiB |", mt.heap_bytes() as f64 / 1048576.0);
    let st = persist_and_load(&mt);
    drop(mt);
    run_queries(&st, threads, iters);
}
