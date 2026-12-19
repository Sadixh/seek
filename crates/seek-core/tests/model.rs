//! Model-based randomised test of the incremental index.
//!
//! Random creations, deletions, renames and moves are applied both to the
//! live index (segment + delta, as the change watcher drives it) and to a
//! plain map of paths. After every step the index must hold exactly the
//! model's paths, every path must resolve, and searches must return the same
//! entries as an index rebuilt from scratch and as a brute-force scan.
//! Compaction (rewriting the segment) happens along the way.

use seek_core::fold::fold;
use seek_core::index::search::{Plan, Source, search};
use seek_core::index::segment::Segment;
use seek_core::index::state::{FsEvent, IndexState};
use seek_core::index::{F_DIR, F_ROOT, MemTable, Meta, NONE};
use seek_core::matcher::Term;
use seek_core::query::Kind;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

const ROOT: &str = "C:\\R";
/// Name parts. No two differ only by case, so the model can compare names
/// exactly (the index compares them case-insensitively, like Windows).
const PARTS: &[&str] = &["a", "b", "d", "e", "ş", "ə", "ж", "1", "_", "ğ"];

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn name(&mut self) -> String {
        (0..1 + self.below(3)).map(|_| PARTS[self.below(PARTS.len())]).collect()
    }
}

fn meta(dir: bool, size: u64) -> Meta {
    Meta { size: if dir { 0 } else { size }, mtime: 1_700_000_000, flags: if dir { F_DIR } else { 0 } }
}

/// Model: path → is_dir (the root is implicit).
type Model = BTreeMap<String, bool>;

fn build(model: &Model) -> MemTable {
    let mut mt = MemTable::new();
    let mut ids: BTreeMap<String, u32> = BTreeMap::new();
    let root = mt.push(NONE, ROOT, &fold(ROOT), Meta { size: 0, mtime: 0, flags: F_DIR | F_ROOT }).unwrap();
    ids.insert(ROOT.to_string(), root);
    // BTreeMap order puts every parent before its children.
    for (path, &dir) in model {
        let (parent, name) = path.rsplit_once('\\').unwrap();
        let pid = ids[parent];
        let id = mt.push(pid, name, &fold(name), meta(dir, name.len() as u64)).unwrap();
        ids.insert(path.clone(), id);
    }
    mt
}

fn paths_of(mt: &MemTable) -> BTreeSet<String> {
    (1..mt.len() as u32).map(|i| mt.path(i)).collect()
}

fn dirs(model: &Model) -> Vec<String> {
    std::iter::once(ROOT.to_string()).chain(model.iter().filter(|(_, d)| **d).map(|(p, _)| p.clone())).collect()
}

fn remove_tree(model: &mut Model, path: &str) {
    let prefix = format!("{path}\\");
    model.retain(|p, _| p != path && !p.starts_with(&prefix));
}

fn hits(src: Source<'_>, term: &Term) -> BTreeSet<String> {
    let terms = [term.clone()];
    let plan = Plan {
        terms: &terms,
        excludes: &[],
        exts: &[],
        kind: Kind::Any,
        path_terms: &[],
        scope: Vec::new(),
        size: None,
        date: None,
        show_hidden: true,
        fuzzy: false,
        limit: 100_000,
        now: 1_700_000_000,
    };
    let found = search(src, &plan, 1, &|| false);
    assert!(!found.cancelled);
    found.hits.iter().map(|h| src.path(h.id)).collect()
}

/// One random change, applied to the model; returns the matching event.
fn step(rng: &mut Rng, model: &mut Model, create_only: bool) -> Option<FsEvent> {
    let ds = dirs(model);
    let entries: Vec<(String, bool)> = model.iter().map(|(p, d)| (p.clone(), *d)).collect();
    match if create_only { 0 } else { rng.below(10) } {
        // Create a file or folder.
        0..=4 => {
            let parent = &ds[rng.below(ds.len())];
            let dir = rng.below(3) == 0;
            let path = format!("{parent}\\{}", rng.name());
            if model.contains_key(&path) {
                return None;
            }
            model.insert(path.clone(), dir);
            Some(FsEvent::Upsert { path, meta: meta(dir, 1) })
        }
        // Delete (folders with their contents).
        5 | 6 if !entries.is_empty() => {
            let (path, _) = &entries[rng.below(entries.len())];
            remove_tree(model, path);
            Some(FsEvent::Remove { path: path.clone() })
        }
        // Rename or move; a file may replace an existing file.
        7..=9 if !entries.is_empty() => {
            let (from, dir) = entries[rng.below(entries.len())].clone();
            let to_parent = if rng.below(2) == 0 { from.rsplit_once('\\').unwrap().0.to_string() } else { ds[rng.below(ds.len())].clone() };
            if to_parent == from || to_parent.starts_with(&format!("{from}\\")) {
                return None; // into itself
            }
            let to = format!("{to_parent}\\{}", rng.name());
            if to == from {
                return None;
            }
            match model.get(&to) {
                Some(true) => return None, // Windows refuses to replace a folder
                Some(false) if dir => return None,
                Some(false) => {
                    model.remove(&to);
                }
                None => {}
            }
            let prefix = format!("{from}\\");
            let moved: Vec<(String, bool)> = model.iter().filter(|(p, _)| **p == from || p.starts_with(&prefix)).map(|(p, d)| (p.clone(), *d)).collect();
            for (p, d) in moved {
                model.remove(&p);
                model.insert(format!("{to}{}", &p[from.len()..]), d);
            }
            Some(FsEvent::Rename { from, to, meta: Some(meta(dir, 1)) })
        }
        _ => None,
    }
}

fn check(st: &IndexState, model: &Model, rng: &mut Rng, round: usize) {
    let mt = st.to_memtable();
    let expected: BTreeSet<String> = model.keys().cloned().collect();
    assert_eq!(paths_of(&mt), expected, "round {round}: live index differs from the model");
    assert_eq!(st.live_count() as usize, model.len() + 1, "round {round}: count");
    for path in model.keys() {
        let id = st.lookup(path).unwrap_or_else(|| panic!("round {round}: {path} not found"));
        assert_eq!(st.path(id), *path);
        assert!(st.is_alive(id));
    }
    // Searches agree with a fresh rebuild and with brute force.
    let fresh = build(model);
    for _ in 0..4 {
        let text: String = (0..1 + rng.below(2)).map(|_| PARTS[rng.below(PARTS.len())]).collect();
        let term = Term::new(&fold(&text), false);
        let live = hits(Source::State(st), &term);
        let rebuilt = hits(Source::Mem(&fresh), &term);
        let brute: BTreeSet<String> = model.keys().filter(|p| fold(p.rsplit('\\').next().unwrap()).contains(&term.text_str())).cloned().collect();
        assert_eq!(live, rebuilt, "round {round}: {text:?} live vs rebuilt");
        assert_eq!(live, brute, "round {round}: {text:?} vs brute force");
    }
}

trait TermText {
    fn text_str(&self) -> String;
}

impl TermText for Term {
    fn text_str(&self) -> String {
        String::from_utf8(self.text.clone()).unwrap()
    }
}

#[test]
fn incremental_index_matches_model_and_rebuild() {
    for seed in [1u64, 7, 42, 0xDEAD_BEEF, 0x1234_5678_9ABC] {
        let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        // Start from a random tree.
        let mut model = Model::new();
        while model.len() < 300 {
            step(&mut rng, &mut model, true);
        }
        assert!(model.len() > 100, "seed {seed}: initial tree too small");
        let mut st = IndexState::new(Arc::new(Segment::from_memtable(&build(&model), 1).unwrap()));
        check(&st, &model, &mut rng, 0);
        let mut kinds = [0usize; 3];
        for round in 1..=600 {
            if let Some(ev) = step(&mut rng, &mut model, false) {
                kinds[match ev {
                    FsEvent::Upsert { .. } => 0,
                    FsEvent::Remove { .. } => 1,
                    FsEvent::Rename { .. } => 2,
                }] += 1;
                assert!(st.apply(&ev).changed, "seed {seed} round {round}: {ev:?} changed nothing");
            }
            if round % 25 == 0 {
                check(&st, &model, &mut rng, round);
            }
            if round % 150 == 0 {
                // Compaction: the live state becomes the new base segment.
                st = IndexState::new(Arc::new(Segment::from_memtable(&st.to_memtable(), 1).unwrap()));
                check(&st, &model, &mut rng, round);
            }
        }
        assert!(kinds.iter().all(|&k| k >= 50), "seed {seed}: too few events of some kind: {kinds:?}");
    }
}
