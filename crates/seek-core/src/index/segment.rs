//! On-disk index segment: format, writer and validating reader.
//!
//! ```text
//! header (256 bytes)
//!   0  magic "SEEKIDX\0"        8  version u32       12 header size u32
//!   16 entry count u32         20 root count u32     24 config hash u64
//!   32 created (unix) i64      40 payload CRC-32C    44 header CRC-32C
//!   48 payload length u64      56 10 × (offset u64, length u64)
//! sections (8-byte aligned)
//!   0 parent u32[n]   1 fold_off u32[n+1]   2 name_off u32[n+1]
//!   3 first_child u32[n]   4 child_count u32[n]   5 size u64[n]
//!   6 mtime i64[n]   7 flags u8[n]   8 folded names (NUL-terminated)
//!   9 display names (UTF-8)
//! ```
//!
//! Entries are in breadth-first order from the roots: every parent id is
//! smaller than its children's ids, and the children of each directory are
//! contiguous and sorted by folded name.

use super::{Columns, MemTable, NONE};
use crate::crc;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const MAGIC: &[u8; 8] = b"SEEKIDX\0";
/// Current format version.
pub const VERSION: u32 = 1;
const HEADER: usize = 256;
const SECTIONS: usize = 10;

/// Why a segment could not be loaded.
#[derive(Debug)]
pub enum LoadError {
    Io(io::Error),
    Version(u32),
    Corrupt(&'static str),
}

impl std::fmt::Display for LoadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LoadError::Io(e) => write!(f, "I/O error: {e}"),
            LoadError::Version(v) => write!(f, "unsupported index version {v}"),
            LoadError::Corrupt(why) => write!(f, "index is corrupt: {why}"),
        }
    }
}

impl From<io::Error> for LoadError {
    fn from(e: io::Error) -> Self {
        LoadError::Io(e)
    }
}

fn as_u32s(b: &[u8]) -> &[u32] {
    if !(b.as_ptr() as usize).is_multiple_of(4) || !b.len().is_multiple_of(4) {
        return &[];
    }
    // SAFETY: alignment and length were checked; u32 has no invalid bit
    // patterns; the slice borrows `b`, so it cannot outlive the bytes.
    unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u32, b.len() / 4) }
}

fn as_u64s(b: &[u8]) -> &[u64] {
    if !(b.as_ptr() as usize).is_multiple_of(8) || !b.len().is_multiple_of(8) {
        return &[];
    }
    // SAFETY: as in `as_u32s`, for u64.
    unsafe { std::slice::from_raw_parts(b.as_ptr() as *const u64, b.len() / 8) }
}

fn as_i64s(b: &[u8]) -> &[i64] {
    if !(b.as_ptr() as usize).is_multiple_of(8) || !b.len().is_multiple_of(8) {
        return &[];
    }
    // SAFETY: as in `as_u32s`, for i64.
    unsafe { std::slice::from_raw_parts(b.as_ptr() as *const i64, b.len() / 8) }
}

fn rd_u32(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn rd_u64(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

// ───────────────────────────── writer ─────────────────────────────

/// Breadth-first layout of a mem-table.
struct Layout {
    /// new id → old id
    order: Vec<u32>,
    /// old id → new id
    new_id: Vec<u32>,
    first_child: Vec<u32>,
    child_count: Vec<u32>,
    root_count: u32,
}

fn layout(mt: &MemTable) -> Layout {
    let n = mt.len();
    let cols = mt.columns();
    let mut counts = vec![0u32; n + 1];
    let mut roots = Vec::new();
    for (i, &p) in mt.parent.iter().enumerate() {
        if p == NONE {
            roots.push(i as u32);
        } else {
            counts[p as usize + 1] += 1;
        }
    }
    for i in 0..n {
        counts[i + 1] += counts[i];
    }
    let starts = counts; // starts[p]..starts[p+1] are p's children
    let mut fill = starts.clone();
    let mut kids = vec![0u32; n - roots.len()];
    for (i, &p) in mt.parent.iter().enumerate() {
        if p != NONE {
            kids[fill[p as usize] as usize] = i as u32;
            fill[p as usize] += 1;
        }
    }
    for p in 0..n {
        let (a, b) = (starts[p] as usize, starts[p + 1] as usize);
        if b - a > 1 {
            kids[a..b].sort_unstable_by(|&x, &y| {
                cols.folded(x as usize).cmp(cols.folded(y as usize)).then_with(|| cols.name(x as usize).cmp(cols.name(y as usize))).then(x.cmp(&y))
            });
        }
    }
    let mut order = Vec::with_capacity(n);
    let mut new_id = vec![NONE; n];
    for &r in &roots {
        new_id[r as usize] = order.len() as u32;
        order.push(r);
    }
    let mut first_child = vec![0u32; n];
    let mut child_count = vec![0u32; n];
    let mut h = 0;
    while h < order.len() {
        let old = order[h] as usize;
        let (a, b) = (starts[old] as usize, starts[old + 1] as usize);
        first_child[h] = order.len() as u32;
        child_count[h] = (b - a) as u32;
        for &c in &kids[a..b] {
            new_id[c as usize] = order.len() as u32;
            order.push(c);
        }
        h += 1;
    }
    Layout { order, new_id, first_child, child_count, root_count: roots.len() as u32 }
}

struct Sink<'w, W: Write> {
    out: Option<&'w mut W>,
    crc: u32,
    pos: u64,
    buf: Vec<u8>,
}

impl<W: Write> Sink<'_, W> {
    fn put(&mut self, b: &[u8]) -> io::Result<()> {
        self.crc = crc::update(self.crc, b);
        self.pos += b.len() as u64;
        if let Some(w) = &mut self.out {
            w.write_all(b)?;
        }
        Ok(())
    }

    fn pad(&mut self) -> io::Result<()> {
        let rem = (self.pos % 8) as usize;
        if rem != 0 {
            self.put(&[0u8; 8][..8 - rem])?;
        }
        Ok(())
    }

    fn flush_buf(&mut self) -> io::Result<()> {
        let b = std::mem::take(&mut self.buf);
        self.put(&b)?;
        self.buf = b;
        self.buf.clear();
        Ok(())
    }

    fn push(&mut self, b: &[u8]) -> io::Result<()> {
        self.buf.extend_from_slice(b);
        if self.buf.len() >= 1 << 16 {
            self.flush_buf()?;
        }
        Ok(())
    }
}

/// Summary of a written (or dry-run) segment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Summary {
    pub entries: u32,
    pub payload_crc: u32,
    pub payload_len: u64,
    pub config_hash: u64,
}

/// Serialises `mt` in breadth-first order. With `path == None` nothing is
/// written and only the summary (including the payload CRC) is computed.
/// When writing, the file is created at `path.tmp`, flushed to disk and
/// renamed over `path`, so a crash never leaves a half-written index under
/// the final name.
pub fn write(mt: &MemTable, path: Option<&Path>, config_hash: u64, created: i64) -> io::Result<Summary> {
    match path {
        None => write_into::<io::Cursor<Vec<u8>>>(mt, None, config_hash, created),
        Some(p) => {
            let tmp = p.with_extension("tmp");
            let f = File::create(&tmp)?;
            let mut w = io::BufWriter::with_capacity(1 << 18, f);
            let r = write_into(mt, Some(&mut w), config_hash, created).and_then(|s| {
                let f = w.into_inner().map_err(|e| e.into_error())?;
                f.sync_all()?;
                Ok(s)
            });
            match r {
                Ok(s) => {
                    std::fs::rename(&tmp, p)?;
                    Ok(s)
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    Err(e)
                }
            }
        }
    }
}

/// Serialises into any seekable writer (or computes the summary only).
pub fn write_into<W: Write + Seek>(mt: &MemTable, mut out: Option<&mut W>, config_hash: u64, created: i64) -> io::Result<Summary> {
    let lay = layout(mt);
    let n = mt.len();
    let cols = mt.columns();
    if let Some(w) = out.as_deref_mut() {
        w.write_all(&[0u8; HEADER])?;
    }
    let mut s = Sink { out, crc: 0, pos: HEADER as u64, buf: Vec::with_capacity(1 << 16) };
    let mut table = [(0u64, 0u64); SECTIONS];
    let order = &lay.order;

    macro_rules! section {
        ($idx:expr, $body:block) => {{
            s.pad()?;
            let st = s.pos;
            $body
            s.flush_buf()?;
            table[$idx] = (st, s.pos - st);
        }};
    }

    section!(0, {
        for &o in order {
            let p = mt.parent[o as usize];
            let v = if p == NONE { NONE } else { lay.new_id[p as usize] };
            s.push(&v.to_le_bytes())?;
        }
    });
    section!(1, {
        let mut acc = 0u32;
        s.push(&0u32.to_le_bytes())?;
        for &o in order {
            acc += cols.folded(o as usize).len() as u32 + 1;
            s.push(&acc.to_le_bytes())?;
        }
    });
    section!(2, {
        let mut acc = 0u32;
        s.push(&0u32.to_le_bytes())?;
        for &o in order {
            acc += cols.name(o as usize).len() as u32;
            s.push(&acc.to_le_bytes())?;
        }
    });
    section!(3, {
        for &v in &lay.first_child {
            s.push(&v.to_le_bytes())?;
        }
    });
    section!(4, {
        for &v in &lay.child_count {
            s.push(&v.to_le_bytes())?;
        }
    });
    section!(5, {
        for &o in order {
            s.push(&mt.size[o as usize].to_le_bytes())?;
        }
    });
    section!(6, {
        for &o in order {
            s.push(&mt.mtime[o as usize].to_le_bytes())?;
        }
    });
    section!(7, {
        for &o in order {
            s.push(&[mt.flags[o as usize]])?;
        }
    });
    section!(8, {
        for &o in order {
            let a = mt.fold_off[o as usize] as usize;
            let b = mt.fold_off[o as usize + 1] as usize;
            s.push(&mt.fold[a..b])?;
        }
    });
    section!(9, {
        for &o in order {
            s.push(cols.name(o as usize).as_bytes())?;
        }
    });
    s.pad()?;

    let payload_len = s.pos - HEADER as u64;
    let summary = Summary { entries: n as u32, payload_crc: s.crc, payload_len, config_hash };

    if let Some(w) = s.out.take() {
        let mut h = [0u8; HEADER];
        h[0..8].copy_from_slice(MAGIC);
        h[8..12].copy_from_slice(&VERSION.to_le_bytes());
        h[12..16].copy_from_slice(&(HEADER as u32).to_le_bytes());
        h[16..20].copy_from_slice(&(n as u32).to_le_bytes());
        h[20..24].copy_from_slice(&lay.root_count.to_le_bytes());
        h[24..32].copy_from_slice(&config_hash.to_le_bytes());
        h[32..40].copy_from_slice(&created.to_le_bytes());
        h[40..44].copy_from_slice(&summary.payload_crc.to_le_bytes());
        h[48..56].copy_from_slice(&payload_len.to_le_bytes());
        for (i, (off, len)) in table.iter().enumerate() {
            let at = 56 + i * 16;
            h[at..at + 8].copy_from_slice(&off.to_le_bytes());
            h[at + 8..at + 16].copy_from_slice(&len.to_le_bytes());
        }
        let hc = crc::crc32c(&h);
        h[44..48].copy_from_slice(&hc.to_le_bytes());
        w.flush()?;
        w.seek(SeekFrom::Start(0))?;
        w.write_all(&h)?;
        w.flush()?;
    }
    Ok(summary)
}

/// Reads the summary stored in an existing segment header, if valid.
pub fn read_summary(path: &Path) -> Option<Summary> {
    let mut f = File::open(path).ok()?;
    let mut h = [0u8; HEADER];
    f.read_exact(&mut h).ok()?;
    let mut hz = h;
    hz[44..48].fill(0);
    if &h[0..8] != MAGIC || rd_u32(&h, 8) != VERSION || crc::crc32c(&hz) != rd_u32(&h, 44) {
        return None;
    }
    Some(Summary { entries: rd_u32(&h, 16), payload_crc: rd_u32(&h, 40), payload_len: rd_u64(&h, 48), config_hash: rd_u64(&h, 24) })
}

// ───────────────────────────── reader ─────────────────────────────

enum Backing {
    #[cfg(windows)]
    Map(super::mmap::Mmap),
    Owned(Vec<u64>, usize),
}

impl Backing {
    fn bytes(&self) -> &[u8] {
        match self {
            #[cfg(windows)]
            Backing::Map(m) => m.bytes(),
            Backing::Owned(v, len) => {
                // SAFETY: a Vec<u64> buffer viewed as bytes; `len` ≤ capacity in bytes.
                let all = unsafe { std::slice::from_raw_parts(v.as_ptr() as *const u8, v.len() * 8) };
                &all[..*len]
            }
        }
    }
}

/// A loaded, validated, immutable index segment.
pub struct Segment {
    backing: Backing,
    n: u32,
    root_count: u32,
    config_hash: u64,
    created: i64,
    payload_crc: u32,
    sec: [(usize, usize); SECTIONS],
}

impl std::fmt::Debug for Segment {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Segment").field("entries", &self.n).field("roots", &self.root_count).finish()
    }
}

impl Segment {
    /// Maps and validates a segment file.
    #[cfg(windows)]
    pub fn open(path: &Path) -> Result<Segment, LoadError> {
        let m = super::mmap::Mmap::open(path)?;
        Segment::from_backing(Backing::Map(m))
    }

    /// Validates a segment from bytes (copied into an aligned buffer).
    pub fn from_bytes(bytes: &[u8]) -> Result<Segment, LoadError> {
        let mut v = vec![0u64; bytes.len().div_ceil(8)];
        // SAFETY: the Vec<u64> buffer has at least `bytes.len()` bytes.
        let dst = unsafe { std::slice::from_raw_parts_mut(v.as_mut_ptr() as *mut u8, v.len() * 8) };
        dst[..bytes.len()].copy_from_slice(bytes);
        Segment::from_backing(Backing::Owned(v, bytes.len()))
    }

    /// Builds an in-memory segment directly from a mem-table (used by tests
    /// and when the data directory is not writable).
    pub fn from_memtable(mt: &MemTable, config_hash: u64) -> Result<Segment, LoadError> {
        let mut bytes = Vec::new();
        write_to_vec(mt, config_hash, &mut bytes)?;
        Segment::from_bytes(&bytes)
    }

    fn from_backing(backing: Backing) -> Result<Segment, LoadError> {
        let b = backing.bytes();
        if b.len() < HEADER {
            return Err(LoadError::Corrupt("file too small"));
        }
        if &b[0..8] != MAGIC {
            return Err(LoadError::Corrupt("bad magic"));
        }
        let ver = rd_u32(b, 8);
        if ver != VERSION {
            return Err(LoadError::Version(ver));
        }
        if rd_u32(b, 12) as usize != HEADER {
            return Err(LoadError::Corrupt("bad header size"));
        }
        let mut hz = [0u8; HEADER];
        hz.copy_from_slice(&b[..HEADER]);
        hz[44..48].fill(0);
        if crc::crc32c(&hz) != rd_u32(b, 44) {
            return Err(LoadError::Corrupt("header checksum mismatch"));
        }
        let n = rd_u32(b, 16);
        let root_count = rd_u32(b, 20);
        let config_hash = rd_u64(b, 24);
        let created = rd_u64(b, 32) as i64;
        let payload_crc = rd_u32(b, 40);
        let payload_len = rd_u64(b, 48);
        if n as usize > super::MAX_ENTRIES || root_count > n {
            return Err(LoadError::Corrupt("entry count out of range"));
        }
        if payload_len != (b.len() - HEADER) as u64 {
            return Err(LoadError::Corrupt("payload length mismatch"));
        }
        if crc::crc32c(&b[HEADER..]) != payload_crc {
            return Err(LoadError::Corrupt("payload checksum mismatch"));
        }
        let mut sec = [(0usize, 0usize); SECTIONS];
        for (i, s) in sec.iter_mut().enumerate() {
            let at = 56 + i * 16;
            let off = rd_u64(b, at);
            let len = rd_u64(b, at + 8);
            if !off.is_multiple_of(8) || off < HEADER as u64 || off.checked_add(len).is_none_or(|e| e > b.len() as u64) {
                return Err(LoadError::Corrupt("section out of bounds"));
            }
            *s = (off as usize, len as usize);
        }
        let nn = n as usize;
        let expect = [nn * 4, (nn + 1) * 4, (nn + 1) * 4, nn * 4, nn * 4, nn * 8, nn * 8, nn];
        for (i, e) in expect.iter().enumerate() {
            if sec[i].1 != *e {
                return Err(LoadError::Corrupt("section length mismatch"));
            }
        }
        let seg = Segment { backing, n, root_count, config_hash, created, payload_crc, sec };
        seg.validate()?;
        Ok(seg)
    }

    fn sec(&self, i: usize) -> &[u8] {
        let (o, l) = self.sec[i];
        &self.backing.bytes()[o..o + l]
    }

    fn validate(&self) -> Result<(), LoadError> {
        let n = self.n as usize;
        let parent = as_u32s(self.sec(0));
        let fold_off = as_u32s(self.sec(1));
        let name_off = as_u32s(self.sec(2));
        let first = as_u32s(self.sec(3));
        let count = as_u32s(self.sec(4));
        let fold = self.sec(8);
        let names = self.sec(9);
        if parent.len() != n || fold_off.len() != n + 1 || name_off.len() != n + 1 || first.len() != n || count.len() != n {
            return Err(LoadError::Corrupt("misaligned section"));
        }
        if as_u64s(self.sec(5)).len() != n || as_i64s(self.sec(6)).len() != n {
            return Err(LoadError::Corrupt("misaligned section"));
        }
        if fold_off[0] != 0 || fold_off[n] as usize != fold.len() || name_off[0] != 0 || name_off[n] as usize != names.len() {
            return Err(LoadError::Corrupt("arena bounds"));
        }
        let names_str = std::str::from_utf8(names).map_err(|_| LoadError::Corrupt("names are not UTF-8"))?;
        for i in 0..n {
            let (a, b) = (fold_off[i] as usize, fold_off[i + 1] as usize);
            // Later offsets are checked in later rounds, so bound this one
            // before indexing with it.
            if b <= a || b > fold.len() || fold[b - 1] != 0 {
                return Err(LoadError::Corrupt("folded name offsets"));
            }
            let (c, d) = (name_off[i] as usize, name_off[i + 1] as usize);
            if d < c || !names_str.is_char_boundary(c) || !names_str.is_char_boundary(d) {
                return Err(LoadError::Corrupt("name offsets"));
            }
            let p = parent[i];
            if (i as u32) < self.root_count {
                if p != NONE {
                    return Err(LoadError::Corrupt("root has a parent"));
                }
            } else if p as usize >= i {
                return Err(LoadError::Corrupt("parent order"));
            }
        }
        let mut total = 0u64;
        for i in 0..n {
            let (f, c) = (first[i] as usize, count[i] as usize);
            if c == 0 {
                continue;
            }
            if f.checked_add(c).is_none_or(|e| e > n) || f <= i {
                return Err(LoadError::Corrupt("child range"));
            }
            total += c as u64;
            let fold_of = |k: usize| &fold[fold_off[k] as usize..fold_off[k + 1] as usize - 1];
            #[allow(clippy::needless_range_loop)] // `k` indexes parent and the fold offsets
            for k in f..f + c {
                if parent[k] as usize != i {
                    return Err(LoadError::Corrupt("child parent mismatch"));
                }
                if k > f && fold_of(k - 1) > fold_of(k) {
                    return Err(LoadError::Corrupt("children not sorted"));
                }
            }
        }
        if total != (n - self.root_count as usize) as u64 {
            return Err(LoadError::Corrupt("child count total"));
        }
        Ok(())
    }

    /// Column view.
    pub fn columns(&self) -> Columns<'_> {
        let names = self.sec(9);
        Columns {
            parent: as_u32s(self.sec(0)),
            fold_off: as_u32s(self.sec(1)),
            fold: self.sec(8),
            name_off: as_u32s(self.sec(2)),
            names,
            size: as_u64s(self.sec(5)),
            mtime: as_i64s(self.sec(6)),
            flags: self.sec(7),
        }
    }

    /// First child id of every entry.
    pub fn first_child(&self) -> &[u32] {
        as_u32s(self.sec(3))
    }

    /// Child count of every entry.
    pub fn child_count(&self) -> &[u32] {
        as_u32s(self.sec(4))
    }

    /// Number of entries.
    pub fn len(&self) -> u32 {
        self.n
    }

    /// True if the segment has no entries.
    pub fn is_empty(&self) -> bool {
        self.n == 0
    }

    /// Number of root entries (ids `0..root_count`).
    pub fn root_count(&self) -> u32 {
        self.root_count
    }

    /// Hash of the indexing configuration it was built with.
    pub fn config_hash(&self) -> u64 {
        self.config_hash
    }

    /// Creation time (Unix seconds).
    pub fn created(&self) -> i64 {
        self.created
    }

    /// Payload checksum.
    pub fn payload_crc(&self) -> u32 {
        self.payload_crc
    }

    /// Size in bytes.
    pub fn byte_len(&self) -> usize {
        self.backing.bytes().len()
    }

    /// Finds the child of `dir` called `name` (folded form `folded`),
    /// comparing case-insensitively like NTFS.
    pub fn find_child(&self, dir: u32, name: &str, folded: &[u8]) -> Option<u32> {
        let d = dir as usize;
        let (first, count) = (*self.first_child().get(d)? as usize, *self.child_count().get(d)? as usize);
        if count == 0 {
            return None;
        }
        let cols = self.columns();
        let (mut lo, mut hi) = (first, first + count);
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            if cols.folded(mid) < folded {
                lo = mid + 1;
            } else {
                hi = mid;
            }
        }
        let mut k = lo;
        while k < first + count && cols.folded(k) == folded {
            if names_equal(cols.name(k), name) {
                return Some(k as u32);
            }
            k += 1;
        }
        None
    }
}

fn write_to_vec(mt: &MemTable, config_hash: u64, out: &mut Vec<u8>) -> Result<(), LoadError> {
    let mut cur = io::Cursor::new(Vec::new());
    write_into(mt, Some(&mut cur), config_hash, 0)?;
    *out = cur.into_inner();
    Ok(())
}

/// Case-insensitive name equality (ASCII fast path, Unicode lower-casing
/// otherwise).
pub fn names_equal(a: &str, b: &str) -> bool {
    if a.len() == b.len() && a.eq_ignore_ascii_case(b) {
        return true;
    }
    if a.is_ascii() && b.is_ascii() {
        return false;
    }
    a.chars().flat_map(char::to_lowercase).eq(b.chars().flat_map(char::to_lowercase))
}

#[cfg(test)]
mod tests {
    use super::super::{F_DIR, F_ROOT, Meta};
    use super::*;
    use crate::fold::fold;

    fn add(mt: &mut MemTable, parent: u32, name: &str, dir: bool) -> u32 {
        let flags = if dir { F_DIR } else { 0 } | if parent == NONE { F_ROOT } else { 0 };
        mt.push(parent, name, &fold(name), Meta { size: name.len() as u64, mtime: 1000, flags }).unwrap()
    }

    pub(crate) fn sample() -> MemTable {
        let mut mt = MemTable::new();
        let root = add(&mut mt, NONE, "C:\\Root", true);
        let docs = add(&mut mt, root, "Documents", true);
        let pics = add(&mut mt, root, "Pictures", true);
        add(&mut mt, docs, "Report.docx", false);
        add(&mut mt, docs, "notes.txt", false);
        add(&mut mt, pics, "Şəkil.png", false);
        let sub = add(&mut mt, docs, "Archive", true);
        add(&mut mt, sub, "old report.pdf", false);
        add(&mut mt, root, "readme.md", false);
        mt
    }

    #[test]
    fn write_and_load() {
        let mt = sample();
        let seg = Segment::from_memtable(&mt, 42).unwrap();
        assert_eq!(seg.len(), 9);
        assert_eq!(seg.root_count(), 1);
        assert_eq!(seg.config_hash(), 42);
        let cols = seg.columns();
        assert_eq!(cols.name(0), "C:\\Root");
        // Root's children are contiguous and sorted by folded name.
        let f = seg.first_child()[0] as usize;
        let c = seg.child_count()[0] as usize;
        let names: Vec<_> = (f..f + c).map(|k| cols.name(k)).collect();
        assert_eq!(names, ["Documents", "Pictures", "readme.md"]);
        let docs = seg.find_child(0, "DOCUMENTS", b"documents").unwrap();
        let rep = seg.find_child(docs, "report.docx", b"report.docx").unwrap();
        assert_eq!(cols.name(rep as usize), "Report.docx");
        assert!(seg.find_child(docs, "missing", b"missing").is_none());
        let pics = seg.find_child(0, "Pictures", b"pictures").unwrap();
        assert!(seg.find_child(pics, "şəkil.png", fold("şəkil.png").as_bytes()).is_some());
    }

    #[test]
    fn dry_run_matches_written() {
        let mt = sample();
        let dry = write(&mt, None, 7, 0).unwrap();
        let dir = std::env::temp_dir().join(format!("seek-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("x.seek");
        let real = write(&mt, Some(&p), 7, 123).unwrap();
        assert_eq!(dry, real);
        assert_eq!(read_summary(&p), Some(real));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn every_corruption_is_detected() {
        let mt = sample();
        let mut bytes = Vec::new();
        write_to_vec(&mt, 1, &mut bytes).unwrap();
        assert!(Segment::from_bytes(&bytes).is_ok());
        // Flip every byte in turn: loading must fail cleanly, never panic.
        for i in 0..bytes.len() {
            let mut b = bytes.clone();
            b[i] ^= 0x5A;
            assert!(Segment::from_bytes(&b).is_err(), "byte {i} flip not detected");
        }
        // Truncations.
        for len in [0, 10, 255, 256, bytes.len() - 1] {
            assert!(Segment::from_bytes(&bytes[..len]).is_err());
        }
    }

    #[test]
    fn structurally_invalid_but_checksummed_is_rejected() {
        // Recompute checksums after breaking parent order, to exercise the
        // structural validation behind the CRC.
        let mt = sample();
        let mut b = Vec::new();
        write_to_vec(&mt, 1, &mut b).unwrap();
        let off = rd_u64(&b, 56) as usize; // parent section
        b[off + 4 * 3..off + 4 * 3 + 4].copy_from_slice(&5u32.to_le_bytes());
        let pc = crc::crc32c(&b[HEADER..]);
        b[40..44].copy_from_slice(&pc.to_le_bytes());
        b[44..48].fill(0);
        let hc = crc::crc32c(&b[..HEADER]);
        b[44..48].copy_from_slice(&hc.to_le_bytes());
        assert!(matches!(Segment::from_bytes(&b), Err(LoadError::Corrupt(_))));
    }

    #[test]
    fn crafted_files_with_valid_checksums_never_panic() {
        // Anyone who can write the index can also recompute its CRCs, so the
        // structural checks behind them must hold on their own: mutate a few
        // bytes, fix both checksums, then load and walk the result.
        let mt = sample();
        let mut good = Vec::new();
        write_to_vec(&mt, 1, &mut good).unwrap();
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        let (mut loaded, mut rejected) = (0, 0);
        for _ in 0..20_000 {
            let mut b = good.clone();
            for _ in 0..1 + next() % 4 {
                // Header fields after the magic/version/size, or the payload.
                let at = if next() % 4 == 0 { 16 + (next() as usize % (HEADER - 16)) } else { HEADER + (next() as usize % (b.len() - HEADER)) };
                if (40..48).contains(&at) {
                    continue; // the checksums themselves are recomputed below
                }
                b[at] = match next() % 3 {
                    0 => b[at] ^ (1 << (next() % 8)),
                    1 => next() as u8,
                    _ => [0u8, 0xFF, 1, 0x80][next() as usize % 4],
                };
            }
            let pc = crc::crc32c(&b[HEADER..]);
            b[40..44].copy_from_slice(&pc.to_le_bytes());
            b[44..48].fill(0);
            let hc = crc::crc32c(&b[..HEADER]);
            b[44..48].copy_from_slice(&hc.to_le_bytes());
            let Ok(seg) = Segment::from_bytes(&b) else {
                rejected += 1;
                continue;
            };
            loaded += 1;
            let cols = seg.columns();
            for i in 0..seg.len() as usize {
                let _ = (cols.name(i), cols.folded(i), cols.meta(i));
                let (f, c) = (seg.first_child()[i], seg.child_count()[i]);
                for k in f..f + c {
                    let name = cols.name(k as usize).to_string();
                    let folded = cols.folded(k as usize).to_vec();
                    let _ = seg.find_child(i as u32, &name, &folded);
                }
                let _ = seg.find_child(i as u32, "readme.md", b"readme.md");
            }
        }
        // Both outcomes must actually occur, or the test proves nothing.
        assert!(loaded > 100 && rejected > 100, "loaded {loaded}, rejected {rejected}");
    }

    #[test]
    fn empty_table() {
        let seg = Segment::from_memtable(&MemTable::new(), 0).unwrap();
        assert!(seg.is_empty());
    }

    #[test]
    fn name_equality() {
        assert!(names_equal("ABC.txt", "abc.TXT"));
        assert!(names_equal("ŞƏKIL", "şəkil"));
        assert!(!names_equal("a", "b"));
    }
}
