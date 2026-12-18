//! File search over a [`Columns`] view with an optional delta.

use super::state::IndexState;
use super::{Columns, F_DIR, F_HIDDEN, F_LOSSY, F_SYSTEM, MemTable, Meta, NONE};
use crate::matcher::{MatchClass, Myers, NameMatch, Term, match_contiguous, match_typo, stem_end};
use crate::query::{DateRange, Kind, SizeRange};
use memchr::memmem;
use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// One file-system hit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hit {
    pub id: u32,
    pub score: i32,
    pub class: MatchClass,
    /// Highlight in the folded name (`len == 0`: none).
    pub pos: u32,
    pub len: u32,
}

/// What to search for.
#[derive(Clone, Debug)]
pub struct Plan<'q> {
    pub terms: &'q [Term],
    pub excludes: &'q [Term],
    pub exts: &'q [Vec<u8>],
    pub kind: Kind,
    pub path_terms: &'q [Term],
    /// Restrict to descendants of these directories (resolved ids).
    pub scope: Vec<u32>,
    pub size: Option<SizeRange>,
    pub date: Option<DateRange>,
    pub show_hidden: bool,
    pub fuzzy: bool,
    pub limit: usize,
    pub now: i64,
}

/// Outcome of a search.
#[derive(Clone, Debug, Default)]
pub struct Found {
    pub hits: Vec<Hit>,
    /// Number of entries examined.
    pub scanned: u64,
    pub cancelled: bool,
}

const MAX_TERMS: usize = 8;
const SCOPE_BIT: u32 = 1 << 16;
const COMPUTED: u32 = 1 << 31;
/// Upper bound of the depth bonus, used for pruning.
const MAX_DEPTH_BONUS: i32 = 24;

/// Extension of a folded file name ("" if none).
#[inline]
pub fn extension(folded: &[u8]) -> &[u8] {
    let e = stem_end(folded);
    if e < folded.len() { &folded[e + 1..] } else { &[] }
}

fn ext_bonus(ext: &[u8]) -> i32 {
    match ext {
        b"pdf" | b"docx" | b"doc" | b"xlsx" | b"xls" | b"pptx" | b"ppt" | b"txt" | b"md" | b"odt" | b"jpg" | b"jpeg" | b"png" | b"gif" | b"webp" | b"heic"
        | b"mp4" | b"mkv" | b"mov" | b"mp3" | b"flac" | b"wav" | b"exe" | b"lnk" | b"zip" | b"csv" | b"epub" => 15,
        b"tmp" | b"temp" | b"log" | b"bak" | b"old" | b"cache" | b"dat" | b"etl" | b"pf" | b"lock" | b"pyc" | b"o" | b"obj" | b"pdb" | b"d" | b"rmeta"
        | b"rlib" | b"ilk" | b"idx" | b"pack" => -30,
        _ => 0,
    }
}

/// Bonus from metadata (type, recency, hidden). Bounded to [-150, 90].
pub fn meta_bonus(meta: &Meta, folded: &[u8], now: i64) -> i32 {
    let mut b = 0;
    let is_dir = meta.flags & F_DIR != 0;
    if is_dir {
        b += 20;
    } else {
        b += ext_bonus(extension(folded));
    }
    if meta.flags & (F_HIDDEN | F_SYSTEM) != 0 {
        b -= 120;
    }
    let age = now - meta.mtime;
    b += match age {
        a if a < 0 => 0,
        a if a < 86_400 => 50,
        a if a < 7 * 86_400 => 35,
        a if a < 30 * 86_400 => 20,
        a if a < 365 * 86_400 => 5,
        _ => 0,
    };
    b
}

/// Depth bonus: shallow paths are usually more relevant.
#[inline]
pub fn depth_bonus(depth: u32) -> i32 {
    (MAX_DEPTH_BONUS - 3 * depth as i32).max(0)
}

/// Heap ordering key: higher score wins; ties prefer shorter names, then
/// lower ids, so results are deterministic.
type Key = (i32, Reverse<u32>, Reverse<u32>);

struct TopK {
    k: usize,
    heap: BinaryHeap<Reverse<(Key, Hit)>>,
}

impl PartialOrd for Hit {
    fn partial_cmp(&self, o: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(o))
    }
}
impl Ord for Hit {
    fn cmp(&self, o: &Self) -> std::cmp::Ordering {
        self.id.cmp(&o.id)
    }
}

impl TopK {
    fn new(k: usize) -> Self {
        TopK { k, heap: BinaryHeap::with_capacity(k + 1) }
    }

    /// Score below which a candidate cannot enter.
    #[inline]
    fn floor(&self) -> i32 {
        if self.heap.len() < self.k { i32::MIN } else { self.heap.peek().map_or(i32::MIN, |r| r.0.0.0) }
    }

    fn push(&mut self, hit: Hit, name_len: u32) {
        let key = (hit.score, Reverse(name_len), Reverse(hit.id));
        if self.heap.len() < self.k {
            self.heap.push(Reverse((key, hit)));
        } else if let Some(min) = self.heap.peek()
            && key > min.0.0
        {
            self.heap.pop();
            self.heap.push(Reverse((key, hit)));
        }
    }

    fn merge(&mut self, other: TopK) {
        for Reverse((key, hit)) in other.heap {
            self.push(hit, key.1.0);
        }
    }

    fn into_sorted(self) -> Vec<Hit> {
        let mut v: Vec<(Key, Hit)> = self.heap.into_iter().map(|r| r.0).collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.0));
        v.into_iter().map(|(_, h)| h).collect()
    }
}

/// Uniform access to a segment+delta or a mem-table.
#[derive(Clone, Copy)]
pub enum Source<'a> {
    State(&'a IndexState),
    Mem(&'a MemTable),
}

impl<'a> Source<'a> {
    fn cols(&self) -> Columns<'a> {
        match self {
            Source::State(s) => s.seg.columns(),
            Source::Mem(m) => m.columns(),
        }
    }
    fn st(&self) -> Option<&'a IndexState> {
        match self {
            Source::State(s) => Some(s),
            Source::Mem(_) => None,
        }
    }
    fn id_limit(&self) -> u32 {
        match self {
            Source::State(s) => s.id_limit(),
            Source::Mem(m) => m.len() as u32,
        }
    }
    #[inline]
    fn parent(&self, id: u32) -> u32 {
        match self {
            Source::State(s) => s.parent(id),
            Source::Mem(m) => m.parent[id as usize],
        }
    }
    #[inline]
    fn folded(&self, id: u32) -> &'a [u8] {
        match self {
            Source::State(s) => s.folded(id),
            Source::Mem(m) => m.columns().folded(id as usize),
        }
    }
    #[inline]
    fn meta(&self, id: u32) -> Meta {
        match self {
            Source::State(s) => s.meta(id),
            Source::Mem(m) => m.columns().meta(id as usize),
        }
    }
    /// Path of an entry.
    pub fn path(&self, id: u32) -> String {
        match self {
            Source::State(s) => s.path(id),
            Source::Mem(m) => m.path(id),
        }
    }
    /// Display name of an entry.
    pub fn name(&self, id: u32) -> &'a str {
        match self {
            Source::State(s) => s.name(id),
            Source::Mem(m) => m.columns().name(id as usize),
        }
    }
}

/// Lazily computed per-directory bit masks: which terms / path terms match
/// the directory or any of its ancestors, and whether it lies inside the
/// scope. Each search thread has its own memo; only the ancestors of
/// candidates are ever computed.
struct Memo {
    m: Vec<u32>,
    stack: Vec<u32>,
}

impl Memo {
    fn new(ctx: &Ctx<'_, '_>) -> Memo {
        let n = if ctx.needs_masks { ctx.src.id_limit() as usize } else { 0 };
        Memo { m: vec![0u32; n], stack: Vec::new() }
    }

    /// Mask of directory `dir` (accumulated over its ancestors).
    fn mask(&mut self, ctx: &Ctx<'_, '_>, dir: u32) -> u32 {
        if dir == NONE || dir as usize >= self.m.len() {
            return 0;
        }
        let v = self.m[dir as usize];
        if v & COMPUTED != 0 {
            return v & !COMPUTED;
        }
        self.stack.clear();
        let mut cur = dir;
        while cur != NONE && (cur as usize) < self.m.len() && self.m[cur as usize] & COMPUTED == 0 && self.stack.len() < 4096 {
            self.stack.push(cur);
            cur = ctx.parent(cur);
        }
        let mut acc = if cur != NONE && (cur as usize) < self.m.len() { self.m[cur as usize] & !COMPUTED } else { 0 };
        while let Some(x) = self.stack.pop() {
            acc |= ctx.own_mask(x);
            self.m[x as usize] = acc | COMPUTED;
        }
        acc
    }
}

struct Ctx<'a, 'q> {
    src: Source<'a>,
    cols: Columns<'a>,
    st: Option<&'a IndexState>,
    has_dead: bool,
    has_over: bool,
    has_meta: bool,
    plan: &'q Plan<'q>,
    all_terms: u32,
    need_path: u32,
    needs_masks: bool,
    myers: Option<Myers>,
    typo_budget: u32,
}

impl Ctx<'_, '_> {
    #[inline]
    fn is_base(&self, id: u32) -> bool {
        (id as usize) < self.cols.len()
    }

    /// Base entry hidden by the delta (deleted or relocated).
    #[inline]
    fn skip(&self, i: u32) -> bool {
        match self.st {
            Some(s) => (self.has_dead && s.delta.dead.get(i)) || (self.has_over && s.delta.over_bits.get(i)),
            None => false,
        }
    }

    #[inline]
    fn parent(&self, id: u32) -> u32 {
        if self.is_base(id) && !(self.has_over && self.st.is_some_and(|s| s.delta.over_bits.get(id))) {
            self.cols.parent[id as usize]
        } else {
            self.src.parent(id)
        }
    }

    #[inline]
    fn meta(&self, id: u32) -> Meta {
        if self.is_base(id) && !self.has_meta { self.cols.meta(id as usize) } else { self.src.meta(id) }
    }

    fn depth(&self, id: u32) -> u32 {
        let mut d = 0;
        let mut cur = self.parent(id);
        while cur != NONE && d < 4096 {
            d += 1;
            cur = self.parent(cur);
        }
        d
    }

    /// The directory's own mask bits (not including ancestors).
    fn own_mask(&self, id: u32) -> u32 {
        let f = if self.is_base(id) && !(self.has_over && self.st.is_some_and(|s| s.delta.over_bits.get(id))) {
            self.cols.folded(id as usize)
        } else {
            self.src.folded(id)
        };
        let mut b = 0u32;
        for (i, t) in self.plan.terms.iter().enumerate().take(MAX_TERMS) {
            if t.is_in(f) {
                b |= 1 << i;
            }
        }
        for (i, t) in self.plan.path_terms.iter().enumerate().take(MAX_TERMS) {
            if t.is_in(f) {
                b |= 1 << (8 + i);
            }
        }
        if self.plan.scope.contains(&id) {
            b |= SCOPE_BIT;
        }
        b
    }

    /// Applies filters and scores one entry. `orig` is the display name.
    #[inline]
    #[allow(clippy::too_many_arguments)]
    fn eval(&self, id: u32, folded: &[u8], orig: &[u8], meta: Meta, typo: bool, top: &mut TopK, memo: &mut Memo) {
        let plan = self.plan;
        let is_dir = meta.flags & F_DIR != 0;
        if meta.flags & F_LOSSY != 0 || (!plan.show_hidden && meta.flags & (F_HIDDEN | F_SYSTEM) != 0) {
            return;
        }
        match plan.kind {
            Kind::Any => {}
            Kind::Folder => {
                if !is_dir {
                    return;
                }
            }
            Kind::File => {
                if is_dir {
                    return;
                }
            }
            Kind::App | Kind::Setting => return,
            k => {
                if is_dir || !k.has_extension(extension(folded)) {
                    return;
                }
            }
        }
        if !plan.exts.is_empty() {
            let e = extension(folded);
            if is_dir || !plan.exts.iter().any(|x| x.as_slice() == e) {
                return;
            }
        }
        if let Some(r) = plan.size
            && (is_dir || meta.size < r.min || meta.size > r.max)
        {
            return;
        }
        if let Some(r) = plan.date
            && (meta.mtime < r.min || meta.mtime > r.max)
        {
            return;
        }
        if plan.excludes.iter().any(|t| t.is_in(folded)) {
            return;
        }

        // Name matching.
        let mut name_mask = 0u32;
        let mut best: Option<NameMatch> = None;
        let mut sum = 0i32;
        if typo {
            // Path and scope requirements are memoised per folder: cheaper
            // than the approximate matcher, so check them first.
            if self.need_path != 0 && memo.mask(self, self.parent(id)) & self.need_path != self.need_path {
                return;
            }
            let Some(my) = self.myers.as_ref() else { return };
            let Some(m) = match_typo(folded, my, &plan.terms[0]) else { return };
            name_mask = 1;
            sum = m.score;
            best = Some(m);
        } else {
            for (i, t) in plan.terms.iter().enumerate().take(MAX_TERMS) {
                if let Some(m) = match_contiguous(folded, orig, t, !is_dir) {
                    name_mask |= 1 << i;
                    sum += m.score;
                    if best.is_none_or(|b| m.score > b.score) {
                        best = Some(m);
                    }
                }
            }
            if !plan.terms.is_empty() && name_mask == 0 {
                return;
            }
        }

        // Path / scope requirements.
        let need = (self.all_terms & !name_mask) | self.need_path;
        if need != 0 {
            let pm = memo.mask(self, self.parent(id));
            if pm & need != need {
                return;
            }
        }

        let nterms = plan.terms.len().min(MAX_TERMS) as i32;
        let text = if nterms == 0 {
            300
        } else if nterms == 1 {
            sum
        } else {
            let path_only = nterms - name_mask.count_ones() as i32;
            let mut s = (sum + 300 * path_only) / nterms;
            if path_only == 0 {
                s += 40;
            }
            s
        };
        let cheap = text + meta_bonus(&meta, folded, plan.now);
        if cheap + MAX_DEPTH_BONUS < top.floor() {
            return;
        }
        let score = cheap + depth_bonus(self.depth(id));
        let (class, pos, len) = best.map_or((MatchClass::Substring, 0, 0), |b| (b.class, b.pos, b.len));
        top.push(Hit { id, score, class, pos, len }, folded.len() as u32);
    }

    /// Evaluates base entry `i`.
    #[inline]
    fn eval_base(&self, i: u32, typo: bool, top: &mut TopK, memo: &mut Memo) {
        if self.skip(i) {
            return;
        }
        let iu = i as usize;
        self.eval(i, self.cols.folded(iu), self.cols.name_bytes(iu), self.meta(i), typo, top, memo);
    }
}

/// Runs a search. `cancel` is polled periodically; when it returns true the
/// search stops and returns what it has, marked cancelled.
pub fn search(src: Source<'_>, plan: &Plan<'_>, threads: usize, cancel: &(dyn Fn() -> bool + Sync)) -> Found {
    let terms_n = plan.terms.len().min(MAX_TERMS);
    let all_terms = if terms_n == 0 { 0 } else { (1u32 << terms_n) - 1 };
    let mut need_path = 0u32;
    for i in 0..plan.path_terms.len().min(MAX_TERMS) {
        need_path |= 1 << (8 + i);
    }
    if !plan.scope.is_empty() {
        need_path |= SCOPE_BIT;
    }
    let st = src.st();
    let mut ctx = Ctx {
        src,
        cols: src.cols(),
        st,
        has_dead: st.is_some_and(|s| s.delta.dead_count > 0),
        has_over: st.is_some_and(|s| !s.delta.over.is_empty()),
        has_meta: st.is_some_and(|s| !s.delta.meta.is_empty()),
        plan,
        all_terms,
        need_path,
        needs_masks: terms_n > 1 || need_path != 0,
        myers: None,
        typo_budget: 0,
    };

    let mut found = run_pass(&ctx, threads, false, cancel);
    if found.cancelled {
        return found;
    }
    // Typo-tolerant pass when exact passes found too little.
    let budget = if terms_n == 1 { crate::matcher::typo_budget(plan.terms[0].len()) } else { 0 };
    if plan.fuzzy && terms_n == 1 && !plan.terms[0].exact && budget > 0 && found.hits.len() < plan.limit {
        ctx.myers = Myers::new(&plan.terms[0].text);
        ctx.typo_budget = budget;
        if ctx.myers.is_some() {
            let extra = run_pass(&ctx, threads, true, cancel);
            found.scanned += extra.scanned;
            found.cancelled = extra.cancelled;
            let mut seen: std::collections::HashSet<u32> = found.hits.iter().map(|h| h.id).collect();
            for h in extra.hits {
                if found.hits.len() >= plan.limit {
                    break;
                }
                if seen.insert(h.id) {
                    found.hits.push(h);
                }
            }
        }
    }
    found
}

fn run_pass(ctx: &Ctx<'_, '_>, threads: usize, typo: bool, cancel: &(dyn Fn() -> bool + Sync)) -> Found {
    let base = ctx.cols.len() as u32;
    let threads = if base < 150_000 { 1 } else { threads.clamp(1, 8) };
    let chunk = (base as usize).div_ceil(threads).max(1) as u32;
    let results: Vec<(TopK, u64, bool)> = if threads == 1 {
        vec![scan_range(ctx, 0, base, typo, cancel)]
    } else {
        std::thread::scope(|s| {
            let handles: Vec<_> = (0..threads as u32)
                .map(|t| {
                    let (a, b) = (t * chunk, ((t + 1) * chunk).min(base));
                    s.spawn(move || scan_range(ctx, a, b, typo, cancel))
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap_or_else(|_| (TopK::new(1), 0, true))).collect()
        })
    };
    let mut top = TopK::new(ctx.plan.limit.max(1));
    let mut scanned = 0;
    let mut cancelled = false;
    for (t, s, c) in results {
        top.merge(t);
        scanned += s;
        cancelled |= c;
    }
    // Delta entries: relocated base entries and added entries.
    if let Some(st) = ctx.st {
        let mut memo = Memo::new(ctx);
        for (&id, o) in &st.delta.over {
            if st.is_alive(id) {
                ctx.eval(id, &o.folded, o.name.as_bytes(), st.meta(id), typo, &mut top, &mut memo);
            }
        }
        for (i, a) in st.delta.added.iter().enumerate() {
            if !a.dead {
                ctx.eval(base + i as u32, &a.folded, a.name.as_bytes(), a.meta, typo, &mut top, &mut memo);
            }
        }
    }
    Found { hits: top.into_sorted(), scanned, cancelled }
}

/// Byte value → bit of one of 64 classes: letters and digits get their own
/// class, other bytes share the rest.
const CLASS_BIT: [u64; 256] = {
    let mut t = [0u64; 256];
    let mut i = 0;
    while i < 256 {
        let b = i as u8;
        let class = match b {
            b'a'..=b'z' => b - b'a',
            b'0'..=b'9' => 26 + (b - b'0'),
            0x80..=0xFF => 36 + (b & 15),
            _ => 52 + (b % 12),
        };
        t[i] = 1 << class;
        i += 1;
    }
    t
};

/// Set of byte classes present in `s`.
#[inline]
fn byte_classes(s: &[u8]) -> u64 {
    // Four independent accumulators let the CPU overlap the loads.
    let mut m = [0u64; 4];
    let (chunks, rest) = s.as_chunks::<4>();
    for c in chunks {
        m[0] |= CLASS_BIT[c[0] as usize];
        m[1] |= CLASS_BIT[c[1] as usize];
        m[2] |= CLASS_BIT[c[2] as usize];
        m[3] |= CLASS_BIT[c[3] as usize];
    }
    for &c in rest {
        m[0] |= CLASS_BIT[c as usize];
    }
    m[0] | m[1] | m[2] | m[3]
}

/// Necessary condition for `name` to contain the query within `budget`
/// edits (insertions, deletions, substitutions, adjacent transpositions).
/// In any such alignment a query byte is either matched to an equal name
/// byte (transposed pairs included) or costs its own substitution or
/// deletion, so each query byte class missing from the name costs at least
/// one edit.
#[inline]
fn could_be_near(want: u64, name: &[u8], budget: u32) -> bool {
    (want & !byte_classes(name)).count_ones() <= budget
}

/// Calls `f` with every entry in `[a, b)` whose folded name contains
/// `finder`'s needle, in order. Returns false if cancelled.
fn arena_hits(cols: &Columns<'_>, finder: &memmem::Finder<'_>, a: u32, b: u32, cancel: &(dyn Fn() -> bool + Sync), mut f: impl FnMut(u32)) -> bool {
    if a >= b {
        return true;
    }
    let arena_end = cols.fold_off[b as usize] as usize;
    let mut pos = cols.fold_off[a as usize] as usize;
    let mut idx = a as usize;
    let mut checks = 0u32;
    while pos < arena_end {
        let Some(hit) = finder.find(&cols.fold[pos..arena_end]) else { break };
        let p = pos + hit;
        // Advance idx to the entry containing p.
        let off = &cols.fold_off[idx + 1..=b as usize];
        idx += off.partition_point(|&o| (o as usize) <= p);
        if idx >= b as usize {
            break;
        }
        f(idx as u32);
        pos = cols.fold_off[idx + 1] as usize;
        idx += 1;
        checks += 1;
        if checks.is_multiple_of(4096) && cancel() {
            return false;
        }
    }
    true
}

fn scan_range(ctx: &Ctx<'_, '_>, a: u32, b: u32, typo: bool, cancel: &(dyn Fn() -> bool + Sync)) -> (TopK, u64, bool) {
    let mut top = TopK::new(ctx.plan.limit.max(1));
    let mut memo = Memo::new(ctx);
    let cols = &ctx.cols;
    let plan = ctx.plan;

    if typo {
        // Approximate pass. A name is only handed to the (comparatively
        // expensive) bit-parallel matcher if it could be within the edit
        // budget: see `could_be_near`.
        if a >= b {
            return (top, 0, false);
        }
        if ctx.myers.is_none() {
            return (top, 0, false);
        }
        let term = &plan.terms[0].text;
        let want = byte_classes(term);
        for i in a..b {
            if (i - a).is_multiple_of(16_384) && cancel() {
                return (top, (i - a) as u64, true);
            }
            let name = cols.folded(i as usize);
            // `eval` applies the cheap kind, extension and path filters
            // before running the approximate matcher.
            if name.len() + 1 >= term.len() && could_be_near(want, name, ctx.typo_budget) {
                ctx.eval_base(i, true, &mut top, &mut memo);
            }
        }
        return (top, (b - a) as u64, false);
    }

    // Candidate generation by SIMD substring scans of the name arena:
    // every result must contain at least one term in its name, or (with
    // no terms) end in one of the requested extensions.
    let ext_needles: Vec<memmem::Finder<'static>>;
    let needles: Vec<&memmem::Finder<'_>> = if !plan.terms.is_empty() {
        plan.terms.iter().take(MAX_TERMS).map(|t| t.finder()).collect()
    } else if !plan.exts.is_empty() && plan.exts.len() <= 8 {
        ext_needles = plan
            .exts
            .iter()
            .map(|e| {
                let mut n = Vec::with_capacity(e.len() + 2);
                n.push(b'.');
                n.extend_from_slice(e);
                n.push(0);
                memmem::Finder::new(&n).into_owned()
            })
            .collect();
        ext_needles.iter().collect()
    } else {
        Vec::new()
    };

    match needles.len() {
        0 => {
            for i in a..b {
                if (i - a).is_multiple_of(16_384) && cancel() {
                    return (top, (i - a) as u64, true);
                }
                ctx.eval_base(i, false, &mut top, &mut memo);
            }
        }
        1 => {
            let ok = arena_hits(cols, needles[0], a, b, cancel, |i| ctx.eval_base(i, false, &mut top, &mut memo));
            if !ok {
                return (top, 0, true);
            }
        }
        _ => {
            let mut bits = vec![0u64; ((b - a) as usize).div_ceil(64)];
            for n in &needles {
                let ok = arena_hits(cols, n, a, b, cancel, |i| {
                    let k = (i - a) as usize;
                    bits[k / 64] |= 1 << (k % 64);
                });
                if !ok {
                    return (top, 0, true);
                }
            }
            for (w, &word) in bits.iter().enumerate() {
                let mut word = word;
                while word != 0 {
                    let k = word.trailing_zeros() as usize;
                    word &= word - 1;
                    ctx.eval_base(a + (w * 64 + k) as u32, false, &mut top, &mut memo);
                }
            }
        }
    }
    (top, (b - a) as u64, false)
}

/// Resolves `in:` folders for a mem-table (no child index): matches
/// directory paths by comparing full paths of candidates whose name equals
/// the folder's last component.
pub fn resolve_scope_mem(mt: &MemTable, dirs: &[String]) -> Vec<u32> {
    let cols = mt.columns();
    let mut out = Vec::new();
    for d in dirs {
        let last = d.trim_end_matches('\\').rsplit('\\').next().unwrap_or(d);
        let lf = crate::fold::fold(last);
        for i in 0..mt.len() {
            if cols.flags[i] & F_DIR != 0 && (cols.folded(i) == lf.as_bytes() || cols.parent[i] == NONE) && super::segment::names_equal(&mt.path(i as u32), d) {
                out.push(i as u32);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matcher::{Myers, typo_budget};

    /// xorshift64*: deterministic, so failures reproduce.
    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 >> 12;
            self.0 ^= self.0 << 25;
            self.0 ^= self.0 >> 27;
            self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
        }
        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// The prefilter must never reject a name the matcher accepts.
    #[test]
    fn typo_prefilter_is_sound() {
        // Small alphabets make near matches common; include UTF-8 bytes.
        const ALPHA: &[&str] = &["a", "b", "c", "d", "e", "r", "s", "t", "1", "2", "_", ".", "ə", "ş", "ж"];
        let mut rng = Rng(0x5EEC_0001);
        let mut accepted = 0;
        for _ in 0..4000 {
            let plen = 4 + rng.below(6);
            let pat: String = (0..plen).map(|_| ALPHA[rng.below(ALPHA.len())]).collect();
            let Some(my) = Myers::new(pat.as_bytes()) else { continue };
            let budget = typo_budget(pat.len());
            let want = byte_classes(pat.as_bytes());
            for _ in 0..20 {
                // A pattern with a few random edits, inside random text.
                let mut chars: Vec<&str> = pat.chars().map(|c| ALPHA.iter().copied().find(|a| a.starts_with(c)).unwrap_or("a")).collect();
                for _ in 0..rng.below(4) {
                    let at = rng.below(chars.len().max(1));
                    match rng.below(4) {
                        0 if !chars.is_empty() => {
                            chars.remove(at);
                        }
                        1 => chars.insert(at, ALPHA[rng.below(ALPHA.len())]),
                        2 if at + 1 < chars.len() => chars.swap(at, at + 1),
                        _ if !chars.is_empty() => chars[at] = ALPHA[rng.below(ALPHA.len())],
                        _ => {}
                    }
                }
                let pre: String = (0..rng.below(4)).map(|_| ALPHA[rng.below(ALPHA.len())]).collect();
                let post: String = (0..rng.below(4)).map(|_| ALPHA[rng.below(ALPHA.len())]).collect();
                let name = format!("{pre}{}{post}", chars.concat());
                let d = my.distance(name.as_bytes());
                if d <= budget {
                    accepted += 1;
                    assert!(could_be_near(want, name.as_bytes(), budget), "pattern {pat:?} name {name:?} distance {d}");
                }
            }
        }
        assert!(accepted > 10_000, "test should exercise many near matches, got {accepted}");
    }

    #[test]
    fn typo_prefilter_rejects_unrelated_names() {
        let want = byte_classes(b"zzzzqx");
        assert!(!could_be_near(want, b"annual report 2024.pdf", 1));
        assert!(could_be_near(want, b"quiz.txt", 1)); // only x missing
        assert!(could_be_near(byte_classes(b"reprot"), b"report.docx", 1));
    }
}
