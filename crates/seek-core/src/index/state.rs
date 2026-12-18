//! A segment plus its delta: effective entries, path lookup, change
//! application and compaction.

use super::delta::{Added, Delta, Over};
use super::segment::{Segment, names_equal};
use super::{F_DIR, F_ROOT, MemTable, Meta, NONE, join_path};
use crate::fold::fold;
use std::sync::Arc;

/// A path-based file-system change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FsEvent {
    /// Created or modified. Creates the entry if missing, otherwise updates
    /// its metadata.
    Upsert { path: String, meta: Meta },
    /// Deleted (directories are removed with their contents).
    Remove { path: String },
    /// Renamed or moved. `meta` describes the entry at its new path when known.
    Rename { from: String, to: String, meta: Option<Meta> },
}

impl FsEvent {
    /// The path an event refers to (the new path for renames).
    pub fn path(&self) -> &str {
        match self {
            FsEvent::Upsert { path, .. } | FsEvent::Remove { path } => path,
            FsEvent::Rename { to, .. } => to,
        }
    }
}

/// Follow-up work requested after applying an event.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Applied {
    /// Directories whose contents must be scanned (newly created or moved in).
    pub scan: Vec<String>,
    /// True if the index changed.
    pub changed: bool,
}

/// Splits a path into (parent, last component). Drive roots keep their
/// trailing backslash ("C:\").
pub fn split_parent(path: &str) -> Option<(&str, &str)> {
    let p = path.trim_end_matches('\\');
    let i = p.rfind('\\')?;
    let name = &p[i + 1..];
    if name.is_empty() {
        return None;
    }
    let parent = if i == 2 && p.as_bytes().get(1) == Some(&b':') { &path[..3] } else { &p[..i] };
    Some((parent, name))
}

fn starts_with_ci(s: &str, prefix: &str) -> bool {
    s.len() >= prefix.len() && s.is_char_boundary(prefix.len()) && names_equal(&s[..prefix.len()], prefix)
}

/// Segment + delta.
#[derive(Debug)]
pub struct IndexState {
    pub seg: Arc<Segment>,
    pub delta: Delta,
}

impl IndexState {
    /// A state with no changes.
    pub fn new(seg: Arc<Segment>) -> Self {
        let n = seg.len();
        IndexState { seg, delta: Delta::new(n) }
    }

    #[inline]
    fn base_len(&self) -> u32 {
        self.delta.base_len
    }

    /// One past the largest valid id.
    pub fn id_limit(&self) -> u32 {
        self.base_len() + self.delta.added.len() as u32
    }

    fn added(&self, id: u32) -> Option<&Added> {
        id.checked_sub(self.base_len()).and_then(|i| self.delta.added.get(i as usize))
    }

    /// True if `id` refers to an existing entry.
    pub fn is_alive(&self, id: u32) -> bool {
        if id < self.base_len() { !self.delta.dead.get(id) } else { self.added(id).is_some_and(|a| !a.dead) }
    }

    /// Effective parent.
    pub fn parent(&self, id: u32) -> u32 {
        if id < self.base_len() {
            if self.delta.over_bits.get(id)
                && let Some(o) = self.delta.over.get(&id)
            {
                return o.parent;
            }
            self.seg.columns().parent[id as usize]
        } else {
            self.added(id).map_or(NONE, |a| a.parent)
        }
    }

    /// Effective display name.
    pub fn name(&self, id: u32) -> &str {
        if id < self.base_len() {
            if self.delta.over_bits.get(id)
                && let Some(o) = self.delta.over.get(&id)
            {
                return &o.name;
            }
            self.seg.columns().name(id as usize)
        } else {
            self.added(id).map_or("", |a| &a.name)
        }
    }

    /// Effective folded name.
    pub fn folded(&self, id: u32) -> &[u8] {
        if id < self.base_len() {
            if self.delta.over_bits.get(id)
                && let Some(o) = self.delta.over.get(&id)
            {
                return &o.folded;
            }
            self.seg.columns().folded(id as usize)
        } else {
            self.added(id).map_or(&[], |a| &a.folded)
        }
    }

    /// Effective metadata.
    pub fn meta(&self, id: u32) -> Meta {
        if id < self.base_len() {
            if !self.delta.meta.is_empty()
                && let Some(m) = self.delta.meta.get(&id)
            {
                return *m;
            }
            self.seg.columns().meta(id as usize)
        } else {
            self.added(id).map_or_else(Meta::default, |a| a.meta)
        }
    }

    /// Full path of an entry.
    pub fn path(&self, id: u32) -> String {
        let mut parts: Vec<&str> = Vec::with_capacity(16);
        let mut cur = id;
        let mut guard = 0;
        while cur != NONE && guard < 4096 {
            parts.push(self.name(cur));
            cur = self.parent(cur);
            guard += 1;
        }
        join_path(parts.iter().rev().copied())
    }

    /// Depth below its root (roots are 0).
    pub fn depth(&self, id: u32) -> u32 {
        let mut d = 0;
        let mut cur = self.parent(id);
        while cur != NONE && d < 4096 {
            d += 1;
            cur = self.parent(cur);
        }
        d
    }

    /// Ids of the roots.
    pub fn roots(&self) -> impl Iterator<Item = u32> + '_ {
        (0..self.seg.root_count()).filter(|&r| self.is_alive(r))
    }

    /// Appends the live children of `id` to `out`.
    pub fn children(&self, id: u32, out: &mut Vec<u32>) {
        if id < self.base_len() {
            let (f, c) = (self.seg.first_child()[id as usize], self.seg.child_count()[id as usize]);
            for k in f..f + c {
                if !self.delta.dead.get(k) && !self.delta.over_bits.get(k) {
                    out.push(k);
                }
            }
        }
        if let Some(v) = self.delta.extra.get(&id) {
            for &e in v {
                if self.is_alive(e) && self.parent(e) == id {
                    out.push(e);
                }
            }
        }
    }

    fn find_child(&self, dir: u32, name: &str) -> Option<u32> {
        let folded = fold(name);
        if dir < self.base_len()
            && let Some(k) = self.seg.find_child(dir, name, folded.as_bytes())
            && !self.delta.dead.get(k)
            && !self.delta.over_bits.get(k)
        {
            return Some(k);
        }
        self.delta.extra.get(&dir).and_then(|v| v.iter().copied().find(|&e| self.is_alive(e) && self.parent(e) == dir && names_equal(self.name(e), name)))
    }

    /// The root whose path is the longest prefix of `path`, and the rest.
    fn find_root<'p>(&self, path: &'p str) -> Option<(u32, &'p str)> {
        let mut best: Option<(u32, usize)> = None;
        for r in self.roots() {
            let rp = self.name(r);
            if !starts_with_ci(path, rp) {
                continue;
            }
            let rest = &path[rp.len()..];
            if !(rest.is_empty() || rest.starts_with('\\') || rp.ends_with('\\')) {
                continue;
            }
            if best.is_none_or(|(_, l)| rp.len() > l) {
                best = Some((r, rp.len()));
            }
        }
        best.map(|(r, l)| (r, path[l..].trim_start_matches('\\')))
    }

    /// Resolves a full path to an id.
    pub fn lookup(&self, path: &str) -> Option<u32> {
        let (mut cur, rest) = self.find_root(path.trim_end_matches('\\').trim_end_matches('/')).or_else(|| self.find_root(path))?;
        for comp in rest.split('\\').filter(|c| !c.is_empty()) {
            cur = self.find_child(cur, comp)?;
        }
        Some(cur)
    }

    fn kill(&mut self, id: u32) {
        // Mark the entry and all descendants dead (iteratively).
        let mut stack = vec![id];
        let mut kids = Vec::new();
        while let Some(x) = stack.pop() {
            if !self.is_alive(x) {
                continue;
            }
            kids.clear();
            self.children(x, &mut kids);
            stack.extend_from_slice(&kids);
            let p = self.parent(x);
            if x < self.base_len() {
                self.delta.dead.set(x);
                self.delta.dead_count += 1;
                if self.delta.over.remove(&x).is_some() {
                    self.delta.unlink_extra(p, x);
                }
                self.delta.meta.remove(&x);
            } else {
                let i = (x - self.base_len()) as usize;
                self.delta.added[i].dead = true;
                self.delta.added_dead += 1;
                self.delta.unlink_extra(p, x);
            }
        }
    }

    fn set_meta(&mut self, id: u32, meta: Meta) -> bool {
        let old = self.meta(id);
        // Keep structural flags (root) from the stored entry.
        let meta = Meta { flags: (meta.flags & !F_ROOT) | (old.flags & F_ROOT), ..meta };
        if old == meta {
            return false;
        }
        if id < self.base_len() {
            self.delta.meta.insert(id, meta);
        } else {
            let i = (id - self.base_len()) as usize;
            self.delta.added[i].meta = meta;
        }
        true
    }

    fn relocate(&mut self, id: u32, new_parent: u32, new_name: &str) {
        let old_parent = self.parent(id);
        let folded = fold(new_name).into_bytes().into_boxed_slice();
        if id < self.base_len() {
            if self.delta.over_bits.get(id) {
                self.delta.unlink_extra(old_parent, id);
            }
            self.delta.over.insert(id, Over { parent: new_parent, name: new_name.into(), folded });
            self.delta.over_bits.set(id);
        } else {
            self.delta.unlink_extra(old_parent, id);
            let i = (id - self.base_len()) as usize;
            let a = &mut self.delta.added[i];
            a.parent = new_parent;
            a.name = new_name.into();
            a.folded = folded;
        }
        self.delta.link_extra(new_parent, id);
    }

    fn add(&mut self, parent: u32, name: &str, meta: Meta) -> u32 {
        let id = self.id_limit();
        self.delta.added.push(Added {
            parent,
            name: name.into(),
            folded: fold(name).into_bytes().into_boxed_slice(),
            meta: Meta { flags: meta.flags & !F_ROOT, ..meta },
            dead: false,
        });
        self.delta.link_extra(parent, id);
        id
    }

    /// Finds the top-most missing directory on the way to `path`, if its
    /// parent is indexed.
    fn missing_ancestor(&self, path: &str) -> Option<String> {
        let mut cur = path;
        loop {
            let (parent, _) = split_parent(cur)?;
            if let Some(pid) = self.lookup(parent) {
                return self.meta(pid).is_dir().then(|| cur.to_string());
            }
            cur = parent;
        }
    }

    /// Applies one event.
    pub fn apply(&mut self, ev: &FsEvent) -> Applied {
        let mut out = Applied::default();
        match ev {
            FsEvent::Upsert { path, meta } => {
                if let Some(id) = self.lookup(path) {
                    out.changed = self.set_meta(id, *meta);
                    if out.changed && meta.is_dir() && !self.meta(id).is_dir() {
                        out.scan.push(path.clone());
                    }
                } else if let Some((parent, name)) = split_parent(path) {
                    match self.lookup(parent) {
                        Some(pid) if self.meta(pid).is_dir() => {
                            self.add(pid, name, *meta);
                            out.changed = true;
                            if meta.is_dir() {
                                out.scan.push(path.clone());
                            }
                        }
                        Some(_) => {}
                        None => {
                            if let Some(top) = self.missing_ancestor(path) {
                                out.scan.push(top);
                            }
                        }
                    }
                }
            }
            FsEvent::Remove { path } => {
                if let Some(id) = self.lookup(path)
                    && self.meta(id).flags & F_ROOT == 0
                {
                    self.kill(id);
                    out.changed = true;
                }
            }
            FsEvent::Rename { from, to, meta } => {
                let src = self.lookup(from).filter(|&id| self.meta(id).flags & F_ROOT == 0);
                let dst_parent = split_parent(to).and_then(|(p, n)| self.lookup(p).map(|pid| (pid, n)));
                match (src, dst_parent) {
                    (Some(id), Some((pid, name))) if self.meta(pid).is_dir() => {
                        // A rename over an existing entry replaces it.
                        if let Some(existing) = self.find_child(pid, name)
                            && existing != id
                        {
                            self.kill(existing);
                        }
                        self.relocate(id, pid, name);
                        if let Some(m) = meta {
                            self.set_meta(id, *m);
                        }
                        out.changed = true;
                    }
                    (Some(id), _) => {
                        // Moved out of the indexed area.
                        self.kill(id);
                        out.changed = true;
                    }
                    (None, _) => {
                        // Moved in from outside: treat as creation.
                        if let Some(m) = meta {
                            return self.apply(&FsEvent::Upsert { path: to.clone(), meta: *m });
                        }
                    }
                }
            }
        }
        if out.changed {
            self.delta.ops += 1;
        }
        out
    }

    /// Replaces the contents of directory `dir_path` with a freshly scanned
    /// subtree. `sub` must have exactly one root (the directory itself).
    pub fn graft(&mut self, dir_path: &str, sub: &MemTable) -> bool {
        let Some(dir) = self.lookup(dir_path) else { return false };
        if !self.meta(dir).is_dir() || sub.is_empty() {
            return false;
        }
        let mut kids = Vec::new();
        self.children(dir, &mut kids);
        for k in kids {
            self.kill(k);
        }
        let cols = sub.columns();
        let mut map = vec![NONE; sub.len()];
        map[0] = dir;
        for i in 1..sub.len() {
            let p = cols.parent[i];
            let Some(&np) = map.get(p as usize) else { continue };
            if np == NONE {
                continue;
            }
            map[i] = self.add(np, cols.name(i), cols.meta(i));
        }
        self.delta.ops += 1;
        true
    }

    /// Number of live entries.
    pub fn live_count(&self) -> u64 {
        (self.base_len() - self.delta.dead_count) as u64 + (self.delta.added.len() as u64 - self.delta.added_dead as u64)
    }

    /// Materialises the effective tree (breadth-first) for compaction.
    pub fn to_memtable(&self) -> MemTable {
        let mut mt = MemTable::new();
        let mut queue: Vec<(u32, u32)> = Vec::new(); // (old id, new id)
        for r in self.roots() {
            let name = self.name(r).to_string();
            if let Some(nid) = mt.push(NONE, &name, &fold(&name), self.meta(r)) {
                queue.push((r, nid));
            }
        }
        let mut h = 0;
        let mut kids = Vec::new();
        while h < queue.len() {
            let (old, new) = queue[h];
            h += 1;
            if !self.meta(old).is_dir() {
                continue;
            }
            kids.clear();
            self.children(old, &mut kids);
            for &k in &kids {
                let f = std::str::from_utf8(self.folded(k)).unwrap_or("");
                if let Some(nid) = mt.push(new, self.name(k), f, self.meta(k)) {
                    queue.push((k, nid));
                }
            }
        }
        mt
    }
}

/// True if `meta` describes a directory.
pub fn is_dir_meta(m: &Meta) -> bool {
    m.flags & F_DIR != 0
}

#[cfg(test)]
mod tests {
    use super::super::F_DIR;
    use super::*;

    fn file(size: u64) -> Meta {
        Meta { size, mtime: 5, flags: 0 }
    }
    fn dir() -> Meta {
        Meta { size: 0, mtime: 5, flags: F_DIR }
    }

    fn state() -> IndexState {
        let mut mt = MemTable::new();
        let add = |mt: &mut MemTable, p: u32, n: &str, m: Meta| mt.push(p, n, &fold(n), m).unwrap();
        let r = add(&mut mt, NONE, "C:\\Root", Meta { flags: F_DIR | F_ROOT, ..dir() });
        let docs = add(&mut mt, r, "Docs", dir());
        add(&mut mt, docs, "a.txt", file(1));
        let sub = add(&mut mt, docs, "Sub", dir());
        add(&mut mt, sub, "deep.txt", file(2));
        add(&mut mt, r, "top.txt", file(3));
        IndexState::new(Arc::new(Segment::from_memtable(&mt, 0).unwrap()))
    }

    fn names(st: &IndexState) -> Vec<String> {
        let mt = st.to_memtable();
        let mut v: Vec<String> = (0..mt.len() as u32).map(|i| mt.path(i)).collect();
        v.sort();
        v
    }

    #[test]
    fn lookup_and_paths() {
        let st = state();
        let id = st.lookup("C:\\Root\\Docs\\Sub\\deep.txt").unwrap();
        assert_eq!(st.path(id), "C:\\Root\\Docs\\Sub\\deep.txt");
        assert_eq!(st.lookup("c:\\root\\DOCS\\a.TXT").map(|i| st.name(i).to_string()), Some("a.txt".into()));
        assert!(st.lookup("C:\\Root\\nope").is_none());
        assert!(st.lookup("C:\\Rootx\\Docs").is_none());
        assert_eq!(st.lookup("C:\\Root\\"), Some(0));
        assert_eq!(st.depth(id), 3);
    }

    #[test]
    fn create_modify_remove() {
        let mut st = state();
        let r = st.apply(&FsEvent::Upsert { path: "C:\\Root\\Docs\\new.md".into(), meta: file(9) });
        assert!(r.changed && r.scan.is_empty());
        let id = st.lookup("C:\\Root\\Docs\\new.md").unwrap();
        assert_eq!(st.meta(id).size, 9);
        st.apply(&FsEvent::Upsert { path: "C:\\Root\\Docs\\new.md".into(), meta: file(10) });
        assert_eq!(st.meta(id).size, 10);
        let r = st.apply(&FsEvent::Upsert { path: "C:\\Root\\NewDir".into(), meta: dir() });
        assert_eq!(r.scan, vec!["C:\\Root\\NewDir".to_string()]);
        st.apply(&FsEvent::Remove { path: "C:\\Root\\Docs".into() });
        assert!(st.lookup("C:\\Root\\Docs\\Sub\\deep.txt").is_none());
        assert!(st.lookup("C:\\Root\\Docs\\new.md").is_none());
        assert_eq!(names(&st), ["C:\\Root", "C:\\Root\\NewDir", "C:\\Root\\top.txt"]);
        // Roots cannot be removed by events.
        st.apply(&FsEvent::Remove { path: "C:\\Root".into() });
        assert!(st.lookup("C:\\Root").is_some());
    }

    #[test]
    fn rename_and_move() {
        let mut st = state();
        st.apply(&FsEvent::Rename { from: "C:\\Root\\Docs\\Sub".into(), to: "C:\\Root\\Docs\\Renamed".into(), meta: None });
        assert!(st.lookup("C:\\Root\\Docs\\Sub").is_none());
        let d = st.lookup("C:\\Root\\Docs\\Renamed\\deep.txt").unwrap();
        assert_eq!(st.path(d), "C:\\Root\\Docs\\Renamed\\deep.txt");
        // Move a directory to another parent.
        st.apply(&FsEvent::Rename { from: "C:\\Root\\Docs\\Renamed".into(), to: "C:\\Root\\Moved".into(), meta: None });
        assert_eq!(st.path(d), "C:\\Root\\Moved\\deep.txt");
        // Rename over an existing file replaces it.
        st.apply(&FsEvent::Rename { from: "C:\\Root\\top.txt".into(), to: "C:\\Root\\Docs\\a.txt".into(), meta: Some(file(3)) });
        let a = st.lookup("C:\\Root\\Docs\\a.txt").unwrap();
        assert_eq!(st.meta(a).size, 3);
        assert!(st.lookup("C:\\Root\\top.txt").is_none());
        // Rename of an added entry.
        st.apply(&FsEvent::Upsert { path: "C:\\Root\\x.txt".into(), meta: file(1) });
        st.apply(&FsEvent::Rename { from: "C:\\Root\\x.txt".into(), to: "C:\\Root\\y.txt".into(), meta: None });
        assert!(st.lookup("C:\\Root\\x.txt").is_none());
        assert!(st.lookup("C:\\Root\\y.txt").is_some());
        // Moved out of the index.
        st.apply(&FsEvent::Rename { from: "C:\\Root\\y.txt".into(), to: "D:\\elsewhere\\y.txt".into(), meta: None });
        assert!(st.lookup("C:\\Root\\y.txt").is_none());
        assert_eq!(names(&st), ["C:\\Root", "C:\\Root\\Docs", "C:\\Root\\Docs\\a.txt", "C:\\Root\\Moved", "C:\\Root\\Moved\\deep.txt",]);
    }

    #[test]
    fn compaction_round_trip() {
        let mut st = state();
        st.apply(&FsEvent::Upsert { path: "C:\\Root\\Docs\\Sub\\n.txt".into(), meta: file(1) });
        st.apply(&FsEvent::Rename { from: "C:\\Root\\Docs".into(), to: "C:\\Root\\Papers".into(), meta: None });
        let before = names(&st);
        let seg = Segment::from_memtable(&st.to_memtable(), 0).unwrap();
        let st2 = IndexState::new(Arc::new(seg));
        assert_eq!(names(&st2), before);
        assert!(st2.lookup("C:\\Root\\Papers\\Sub\\n.txt").is_some());
    }

    #[test]
    fn graft_subtree() {
        let mut st = state();
        st.apply(&FsEvent::Upsert { path: "C:\\Root\\In".into(), meta: dir() });
        let mut sub = MemTable::new();
        let r = sub.push(NONE, "C:\\Root\\In", "c:\\root\\in", dir()).unwrap();
        let d = sub.push(r, "inner", "inner", dir()).unwrap();
        sub.push(d, "f.txt", "f.txt", file(1)).unwrap();
        assert!(st.graft("C:\\Root\\In", &sub));
        assert!(st.lookup("C:\\Root\\In\\inner\\f.txt").is_some());
        // Grafting again replaces, never duplicates.
        assert!(st.graft("C:\\Root\\In", &sub));
        let mut kids = Vec::new();
        let id = st.lookup("C:\\Root\\In").unwrap();
        st.children(id, &mut kids);
        assert_eq!(kids.len(), 1);
    }

    #[test]
    fn missing_parent_requests_scan() {
        let mut st = state();
        let r = st.apply(&FsEvent::Upsert { path: "C:\\Root\\A\\B\\c.txt".into(), meta: file(1) });
        assert_eq!(r.scan, vec!["C:\\Root\\A".to_string()]);
        let r = st.apply(&FsEvent::Upsert { path: "Z:\\outside\\c.txt".into(), meta: file(1) });
        assert!(r.scan.is_empty() && !r.changed);
    }

    #[test]
    fn split() {
        assert_eq!(split_parent("C:\\a"), Some(("C:\\", "a")));
        assert_eq!(split_parent("C:\\a\\b\\"), Some(("C:\\a", "b")));
        assert_eq!(split_parent("C:\\"), None);
        assert_eq!(split_parent("\\\\srv\\share\\x"), Some(("\\\\srv\\share", "x")));
    }
}
