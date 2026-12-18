//! The file index: an immutable, memory-mapped [`segment::Segment`] plus an
//! in-memory [`delta::Delta`] of changes, or a growing [`MemTable`] while the
//! first scan is still running.

pub mod delta;
#[cfg(windows)]
pub mod mmap;
pub mod search;
pub mod segment;
pub mod state;

#[cfg(target_endian = "big")]
compile_error!("the Seek index format is little-endian");

/// Entry is a directory.
pub const F_DIR: u8 = 1;
/// Entry has the hidden attribute.
pub const F_HIDDEN: u8 = 2;
/// Entry has the system attribute.
pub const F_SYSTEM: u8 = 4;
/// Entry is a reparse point (junction, symbolic link, …).
pub const F_LINK: u8 = 8;
/// Entry is an index root (its name is a full path).
pub const F_ROOT: u8 = 16;
/// Name was not valid UTF-16; it is displayed lossily and cannot be opened.
pub const F_LOSSY: u8 = 32;
/// Cloud placeholder or offline file: never read its content.
pub const F_OFFLINE: u8 = 64;

/// Parent id of root entries.
pub const NONE: u32 = u32::MAX;

/// Metadata of an entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Meta {
    pub size: u64,
    /// Modification time, Unix seconds.
    pub mtime: i64,
    pub flags: u8,
}

impl Meta {
    /// True for directories.
    #[inline]
    pub fn is_dir(&self) -> bool {
        self.flags & F_DIR != 0
    }
}

/// A read-only columnar view shared by segments and mem-tables.
#[derive(Clone, Copy)]
pub struct Columns<'a> {
    pub parent: &'a [u32],
    pub fold_off: &'a [u32],
    pub fold: &'a [u8],
    pub name_off: &'a [u32],
    /// Display-name arena (UTF-8; validated when a segment is loaded).
    pub names: &'a [u8],
    pub size: &'a [u64],
    pub mtime: &'a [i64],
    pub flags: &'a [u8],
}

impl<'a> Columns<'a> {
    /// Number of entries.
    #[inline]
    pub fn len(&self) -> usize {
        self.parent.len()
    }

    /// True if there are no entries.
    #[inline]
    pub fn is_empty(&self) -> bool {
        self.parent.is_empty()
    }

    /// Folded name of entry `i` (without the NUL terminator).
    #[inline]
    pub fn folded(&self, i: usize) -> &'a [u8] {
        &self.fold[self.fold_off[i] as usize..self.fold_off[i + 1] as usize - 1]
    }

    /// Display name of entry `i`.
    #[inline]
    pub fn name(&self, i: usize) -> &'a str {
        // Names are validated at load time; checking one short slice again
        // is cheap and keeps this safe even for a hand-built view.
        std::str::from_utf8(self.name_bytes(i)).unwrap_or("\u{FFFD}")
    }

    /// Display name bytes of entry `i` (no UTF-8 check).
    #[inline]
    pub fn name_bytes(&self, i: usize) -> &'a [u8] {
        &self.names[self.name_off[i] as usize..self.name_off[i + 1] as usize]
    }

    /// Metadata of entry `i`.
    #[inline]
    pub fn meta(&self, i: usize) -> Meta {
        Meta { size: self.size[i], mtime: self.mtime[i], flags: self.flags[i] }
    }
}

/// Growable in-memory table used while scanning. Parents always have smaller
/// ids than their children.
#[derive(Debug, Default, Clone)]
pub struct MemTable {
    pub parent: Vec<u32>,
    pub fold_off: Vec<u32>,
    pub fold: Vec<u8>,
    pub name_off: Vec<u32>,
    pub names: String,
    pub size: Vec<u64>,
    pub mtime: Vec<i64>,
    pub flags: Vec<u8>,
}

/// Hard cap on entries (keeps every offset within `u32`).
pub const MAX_ENTRIES: usize = 50_000_000;

impl MemTable {
    /// Creates an empty table.
    pub fn new() -> Self {
        MemTable { fold_off: vec![0], name_off: vec![0], ..Default::default() }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.parent.len()
    }

    /// True if empty.
    pub fn is_empty(&self) -> bool {
        self.parent.is_empty()
    }

    /// Appends an entry. `folded` must be `crate::fold::fold(name)`.
    /// Returns `None` when the table is full.
    pub fn push(&mut self, parent: u32, name: &str, folded: &str, meta: Meta) -> Option<u32> {
        let id = self.parent.len();
        if id >= MAX_ENTRIES || self.fold.len() + folded.len() + 1 >= u32::MAX as usize || self.names.len() + name.len() >= u32::MAX as usize {
            return None;
        }
        debug_assert!(parent == NONE || (parent as usize) < id);
        self.parent.push(parent);
        self.fold.extend_from_slice(folded.as_bytes());
        self.fold.push(0);
        self.fold_off.push(self.fold.len() as u32);
        self.names.push_str(name);
        self.name_off.push(self.names.len() as u32);
        self.size.push(meta.size);
        self.mtime.push(meta.mtime);
        self.flags.push(meta.flags);
        Some(id as u32)
    }

    /// Column view.
    pub fn columns(&self) -> Columns<'_> {
        Columns {
            parent: &self.parent,
            fold_off: &self.fold_off,
            fold: &self.fold,
            name_off: &self.name_off,
            names: self.names.as_bytes(),
            size: &self.size,
            mtime: &self.mtime,
            flags: &self.flags,
        }
    }

    /// Approximate heap bytes used.
    pub fn heap_bytes(&self) -> usize {
        self.parent.capacity() * 4
            + self.fold_off.capacity() * 4
            + self.fold.capacity()
            + self.name_off.capacity() * 4
            + self.names.capacity()
            + self.size.capacity() * 8
            + self.mtime.capacity() * 8
            + self.flags.capacity()
    }

    /// Full path of entry `i`.
    pub fn path(&self, i: u32) -> String {
        path_from(&self.columns(), i, |_| None)
    }
}

/// Builds the full path of `id` by walking parents. `over` may override the
/// (parent, name) of an entry. Walks at most 4096 levels.
pub(crate) fn path_from<'a>(cols: &Columns<'a>, id: u32, over: impl Fn(u32) -> Option<(u32, &'a str)>) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(16);
    let mut cur = id;
    let mut guard = 0;
    while cur != NONE && guard < 4096 {
        let (p, n) = match over(cur) {
            Some(x) => x,
            None if (cur as usize) < cols.len() => (cols.parent[cur as usize], cols.name(cur as usize)),
            None => break,
        };
        parts.push(n);
        cur = p;
        guard += 1;
    }
    join_path(parts.iter().rev().copied())
}

/// Joins a root path and child names with backslashes.
pub fn join_path<'a>(parts: impl Iterator<Item = &'a str>) -> String {
    let mut s = String::with_capacity(128);
    for (i, p) in parts.enumerate() {
        if i > 0 && !s.ends_with('\\') {
            s.push('\\');
        }
        s.push_str(p);
    }
    s
}
